import { draw, element } from "./chart.js";
import { loadPricer, PricingError } from "./pricer.js";

const $ = (id) => document.getElementById(id);

// ---------------------------------------------------------------- State

// Percentages are kept as typed (25 for 25%). `null` means the input follows
// another one until someone sets it.
const DEFAULTS = {
  put: 1,
  american: 1,
  spot: 100,
  base: 100, // the last share price typed: sets the scale of sliders and strikes
  strike: null,
  days: 90,
  vol: 25,
  rate: 5,
  dividend: 0,
  market: 8.5,
  position: 4,
  k0: null,
  k1: null,
  k2: null,
  k3: null,
  real: null,
  cost: 0.1,
  every: "day",
  v0: 20,
  theta: 20,
  kappa: 2,
  xi: 60,
  rho: -70,
  book: null,
  bookSpot: 100,
  bookRate: 4,
  bookDividend: 1,
  bookDays: 7,
  cell: 20,
  chain: null,
  chainSpot: 100,
  chainRate: 4,
  chainDividend: 1,
  gapStrike: 102,
  gapDays: 150,
};
const state = { ...DEFAULTS };
let view = "option";
let pricer;
const samples = {}; // the text shown in each box until someone types there

const POSITIONS = [
  {
    name: "Straddle",
    strikes: ["Strike"],
    at: [1],
    text: "Buy a call and a put at the same strike. It pays when the price moves far, either way.",
  },
  {
    name: "Strangle",
    strikes: ["Put strike", "Call strike"],
    at: [0.95, 1.05],
    text: "Buy a put below the price and a call above it. It is cheaper than a straddle, but the price must move further.",
  },
  {
    name: "Bull call spread",
    strikes: ["Call bought", "Call sold"],
    at: [1, 1.1],
    text: "Buy a call and sell a higher one. The sale cuts the cost and caps the profit.",
  },
  {
    name: "Butterfly",
    strikes: ["Low call bought", "Two calls sold", "High call bought"],
    at: [0.9, 1, 1.1],
    text: "Buy a low and a high call, and sell two in the middle. It pays when the price ends near the middle.",
  },
  {
    name: "Iron condor",
    strikes: ["Put bought", "Put sold", "Call sold", "Call bought"],
    at: [0.85, 0.95, 1.05, 1.15],
    text: "Sell a put and a call around the price, and buy one of each further out as protection. It pays when the price stays put.",
  },
  {
    name: "Covered call",
    strikes: ["Call sold"],
    at: [1.05],
    text: "Own the share and sell a call above its price. The premium is income, but the upside is capped.",
  },
];

// The rows and columns of the stress test: what volatility is multiplied by, and
// the change in the share price in percent.
const SWINGS = [
  [2, "doubles", "volatility doubles"],
  [1.5, "+50%", "volatility rises by half"],
  [1.25, "+25%", "volatility rises by a quarter"],
  [1, "as now", "volatility stays the same"],
  [0.75, "\u221225%", "volatility falls by a quarter"],
  [0.5, "halves", "volatility halves"],
];
const MOVES = [-20, -15, -10, -5, 0, 5, 10, 15, 20];

// Days between adjustments of the hedge.
const EVERY = {
  once: { name: "Never", text: "at the start only", gap: Infinity },
  month: { name: "Monthly", text: "monthly", gap: 30 },
  week: { name: "Weekly", text: "weekly", gap: 7 },
  day: { name: "Daily", text: "daily", gap: 1 },
  quarter: { name: "4 times a day", text: "four times a day", gap: 0.25 },
};

const PRESETS = {
  "Share index": { v0: 20, theta: 20, kappa: 2, xi: 60, rho: -70 },
  "Currency pair": { v0: 12, theta: 12, kappa: 3, xi: 50, rho: 0 },
  "Calm for now": { v0: 12, theta: 28, kappa: 3, xi: 50, rho: -50 },
  "No smile": { v0: 20, theta: 20, kappa: 2, xi: 1, rho: 0 },
};

// Each method as used for a European option, and for an American one.
const same = (...method) => [method, method];
const METHODS = [
  [
    ["Black-Scholes formula", "Exact"],
    ["Exercise boundary", "Finds when to exercise, then prices that. The most accurate here"],
  ],
  same("Leisen-Reimer tree", "501 up-or-down steps, centred on the strike"),
  same("Cox-Ross-Rubinstein tree", "501 up-or-down steps, the textbook version"),
  same("Finite differences", "The pricing equation on a grid of 800 prices and 400 dates"),
  [
    ["Simulation", "100,000 random paths"],
    ["Simulation", "20,000 random paths, with 50 dates to exercise on"],
  ],
];

// ---------------------------------------------------------------- Inputs

/** Rounds a price to a natural strike, such as 105 or 25,000. */
function round(price) {
  const step = 10 ** (Math.floor(Math.log10(state.base) + 1e-9) - 1) / 2;
  return Number((Math.max(1, Math.round(price / step)) * step).toPrecision(12));
}

const around = () => {
  const step = 10 ** Math.floor(Math.log10(state.base) + 1e-9) / 200;
  return [round(0.5 * state.base), round(1.5 * state.base), step];
};
const price = { low: 0.01, high: 1e6, slide: around };
const percentage = { unit: "%", low: 0, high: 50 };
const wing = (i) => ({
  ...price,
  label: () => POSITIONS[state.position].strikes[i],
  follow: () => round(POSITIONS[state.position].at[i] * state.base),
});

const FIELDS = {
  spot: { ...price, label: "Share price" },
  strike: { ...price, label: "Strike", follow: () => round(1.05 * state.base) },
  days: { label: "Days left", low: 1, high: 3650, slide: [1, 730, 1] },
  vol: { label: "Volatility", unit: "%", low: 1, high: 300, slide: [1, 100, 0.5] },
  rate: { ...percentage, label: "Interest rate", slide: [0, 15, 0.25] },
  dividend: { ...percentage, label: "Dividend yield", slide: [0, 15, 0.25] },
  market: { label: "Market price", low: 0, high: 1e6, optional: true },
  k0: wing(0),
  k1: wing(1),
  k2: wing(2),
  k3: wing(3),
  real: {
    label: "Volatility that happens",
    unit: "%",
    low: 1,
    high: 300,
    slide: [1, 100, 0.5],
    follow: () => state.vol,
  },
  cost: {
    label: "Cost of each trade",
    unit: "%",
    low: 0,
    high: 10,
    slide: [0, 1, 0.05],
  },
  v0: {
    label: "Volatility today",
    unit: "%",
    low: 1,
    high: 100,
    slide: [1, 60, 0.5],
    help: "Lifts the near expiries most.",
  },
  theta: {
    label: "Long-run volatility",
    unit: "%",
    low: 1,
    high: 100,
    slide: [1, 60, 0.5],
    help: "The level it drifts back to. Lifts the far expiries most.",
  },
  kappa: {
    label: "Speed of return",
    low: 0.1,
    high: 20,
    slide: [0.1, 10, 0.1],
    help: "How fast it drifts back. Faster means flatter curves.",
  },
  xi: {
    label: "Volatility of volatility",
    unit: "%",
    low: 1,
    high: 200,
    slide: [1, 150, 1],
    help: "How wildly it moves. Bends the curves.",
  },
  rho: {
    label: "Correlation with the share price",
    unit: "%",
    low: -99,
    high: 99,
    slide: [-99, 99, 1],
    help: "Tilts the curves. Below zero, falling prices bring more volatility.",
  },
  bookSpot: { ...price, slide: null, label: "Share price" },
  bookRate: { ...percentage, label: "Interest rate" },
  bookDividend: { ...percentage, label: "Dividend yield" },
  bookDays: { label: "Days ahead", low: 1, high: 365, slide: [1, 60, 1] },
  chainSpot: { ...price, slide: null, label: "Share price" },
  chainRate: { ...percentage, low: -50, label: "Interest rate" },
  chainDividend: { ...percentage, low: -50, label: "Dividend yield" },
  gapStrike: { ...price, slide: null, label: "Strike" },
  gapDays: { label: "Days left", low: 1, high: 3650 },
};

const read = (key) => state[key] ?? FIELDS[key].follow?.() ?? null;
const label = ({ label }) => (typeof label === "function" ? label() : label);

function addFields(place, keys) {
  for (const key of keys) {
    const { unit, slide, help = "" } = FIELDS[key];
    const field = element(
      "div",
      { class: "field" },
      element("label", { for: key }),
      element(
        "div",
        { class: "box" },
        element("input", {
          id: key,
          type: "number",
          inputmode: FIELDS[key].low < 0 ? null : "decimal",
          step: "any",
          "aria-describedby": `${key}-note`,
        }),
        ...(unit ? [element("span", {}, unit)] : []),
      ),
      ...(slide ? [element("input", { id: `${key}-slide`, type: "range" })] : []),
      element("small", { id: `${key}-note` }, help),
    );
    $(place).append(field);
  }
}

function addChoices(place, name, options) {
  for (const [value, text] of options) {
    const input = element("input", {
      type: "radio",
      name,
      value,
      id: `${name}-${value}`,
    });
    $(place).append(element("label", {}, input, text));
  }
}

/** The stress test is a table of radio buttons, so arrow keys move through it. */
function addGrid() {
  const sign = (move) => (move > 0 ? "+" : move < 0 ? "\u2212" : "");
  const heads = MOVES.map((move) =>
    element("th", { scope: "col" }, `${sign(move)}${Math.abs(move)}%`),
  );
  const lines = SWINGS.map(([, name], row) => {
    const cells = MOVES.map((_, column) => {
      const value = row * MOVES.length + column;
      const input = element("input", { type: "radio", name: "cell", value, id: `cell-${value}` });
      return element("td", {}, element("label", {}, input, " "));
    });
    return element("tr", {}, element("th", { scope: "row" }, name), ...cells);
  });
  $("grid").append(element("tr", {}, element("td"), ...heads), ...lines);
}

/** Shows the state in every input, except the one being typed in. */
function showInputs() {
  for (const [key, field] of Object.entries(FIELDS)) {
    const [input, slider] = [$(key), $(`${key}-slide`)];
    const text = label(field);
    input.closest(".field").hidden = !text;
    if (!text) continue;
    input.closest(".field").querySelector("label").textContent = text;
    const value = read(key);
    if (document.activeElement !== input) {
      input.value = value == null ? "" : Number(value.toPrecision(10));
      complain(key, "");
    }
    if (slider) {
      const { slide } = field;
      const [min, max, step] = typeof slide === "function" ? slide() : slide;
      Object.assign(slider, { min, max, step });
      slider.value = value;
      slider.setAttribute("aria-label", `${text} slider`);
    }
  }
  for (const name of ["put", "american", "position", "every", "cell"]) {
    $(`${name}-${state[name]}`).checked = true;
  }
  for (const [box, sample] of Object.entries(samples)) {
    if (document.activeElement !== $(box)) $(box).value = state[box] ?? sample;
  }
}

function complain(key, problem) {
  $(key).setAttribute("aria-invalid", Boolean(problem));
  $(`${key}-note`).textContent = problem || (FIELDS[key].help ?? "");
  $(`${key}-note`).classList.toggle("error", Boolean(problem));
}

function onInput({ target }) {
  const key = target.id.replace("-slide", "");
  const field = FIELDS[key];
  if (field) {
    const value = target.valueAsNumber;
    const empty = field.optional && target.value === "";
    if (!empty && !(value >= field.low && value <= field.high)) {
      const [low, high] = [field.low, field.high].map((v) => v.toLocaleString());
      complain(key, `Enter a number from ${low} to ${high}.`);
      return;
    }
    complain(key, "");
    state[key] = empty ? null : value;
    if (key === "spot" && target.type === "number" && value !== state.base) {
      state.base = value;
      state.market = null;
    }
  } else if (key in samples) {
    state[key] = target.value;
  } else if (target.name in state) {
    const { value } = target;
    state[target.name] = target.name === "every" ? value : Number(value);
    if (target.name === "position") centre();
  } else {
    return;
  }
  refresh();
}

function centre() {
  for (const key of ["k0", "k1", "k2", "k3"]) state[key] = null;
}

// ---------------------------------------------------------------- Words and numbers

function decimals(value, digits) {
  // Rounding first, and adding 0, avoids a minus sign in front of 0.00.
  const text = (Number(value.toFixed(digits)) + 0).toLocaleString(undefined, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
  return text.replace("-", "\u2212");
}

/** Two decimals, or two significant digits for a small amount. */
function money(value) {
  const size = Math.abs(value);
  if (size < 5e-7) return decimals(0, 2);
  if (size >= 1e5) return decimals(value, 0);
  return decimals(value, size >= 0.1 ? 2 : Math.min(7, 1 - Math.floor(Math.log10(size))));
}

/** Three significant digits, for the Greeks. */
function precise(value) {
  const size = Math.abs(value);
  if (size < 5e-7) return "0";
  if (size >= 1) return money(value);
  return decimals(value, Math.min(7, 2 - Math.floor(Math.log10(size))));
}

const percent = (value, digits = 1) => `${decimals(100 * value, digits)}%`;
const percentAxis = (value, digits) => percent(value, Math.max(0, digits - 2));
const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;
const sentence = (text) => text[0].toUpperCase() + text.slice(1) + ".";
/** The library's reason for refusing an input. Any other error is a bug. */
function refusal(error) {
  if (error instanceof PricingError) return error.message;
  throw error;
}
const change = (value) => `${value >= 0 ? "Gains" : "Loses"} ${money(Math.abs(value))}`;

function duration(years) {
  const months = Math.round(12 * years);
  if (months >= 1 && Math.abs(12 * years - months) < 0.05) {
    return months % 12 ? plural(months, "month") : plural(months / 12, "year");
  }
  return plural(Math.max(1, Math.round(365 * years)), "day");
}

/** The text of a box, with the separators that spreadsheets use made commas. */
function typed(box) {
  const text = state[box] ?? samples[box];
  if (!text.trim()) throw new PricingError("the box is empty");
  return text.replace(/[;\t]/g, ",");
}

/** Splits a flat array into rows. */
function rows(values, width) {
  const out = [];
  for (let i = 0; i < values.length; i += width) out.push(values.slice(i, i + width));
  return out;
}

function headline(title, summary) {
  $("headline").textContent = title;
  $("summary").textContent = summary;
}

function figures(place, items) {
  $(place).replaceChildren(
    ...items.map(([name, value, text]) =>
      element(
        "div",
        {},
        element("dt", {}, name),
        element("dd", { class: "value" }, value),
        element("dd", {}, text),
      ),
    ),
  );
}

// ---------------------------------------------------------------- Views

function contract() {
  const [vol, rate, dividend] = ["vol", "rate", "dividend"].map((k) => read(k) / 100);
  return {
    put: state.put,
    american: state.american,
    spot: read("spot"),
    strike: read("strike"),
    years: read("days") / 365,
    vol,
    rate,
    dividend,
    kind: state.put ? "put" : "call",
    style: state.american ? "American" : "European",
  };
}

function showOption() {
  const c = contract();
  const { put, american, spot, strike, years, vol, rate, dividend, kind, style } = c;
  const market = [years, vol, rate, dividend];
  const [value, european, delta, gamma, vega, theta, rho] = pricer.quote(
    put,
    american,
    spot,
    strike,
    ...market,
  );
  const now = Math.max(0, put ? strike - spot : spot - strike);
  const days = plural(read("days"), "day");

  if (american && now > 0 && value - now < 1e-9 * strike) {
    headline(
      `Exercise this ${kind} now for ${money(value)}`,
      put
        ? "The interest you could earn on the strike is worth more than waiting for a better price."
        : "The dividends you would collect are worth more than waiting for a better price.",
    );
  } else {
    headline(
      `This ${style} ${kind} is worth ${money(value)}`,
      `The right to ${put ? "sell" : "buy"} a share at ${money(strike)} ${
        american ? `at any time in the next ${days}` : `in ${days}`
      }, with the share price at ${money(spot)}.`,
    );
  }

  const [min, max] = [
    Math.min(0.75 * strike, 0.95 * spot),
    Math.max(1.25 * strike, 1.05 * spot),
  ];
  const curve = rows(
    pricer.value_curve(put, american, strike, ...market, min, max, 121),
    3,
  );
  const payoff = [min, strike, max].map((s) => [
    s,
    Math.max(0, put ? strike - s : s - strike),
  ]);
  const top = Math.max(...curve.flatMap(([, today, end]) => [today, end]));
  draw($("chart-option"), {
    x: { min, max, label: "Share price", format: decimals },
    y: { min: 0, max: 1.04 * top, format: decimals },
    legend: [
      { name: "Worth today", color: "var(--gain)" },
      { name: "Worth if used at once", color: "var(--soft)" },
      { name: "Value of waiting", color: "var(--gain-wash)", area: true },
    ],
    areas: [
      { points: curve.map(([s, , end]) => [s, 0, end]), color: "var(--grey-wash)" },
      {
        points: curve.map(([s, today, end]) => [s, end, today]),
        color: "var(--gain-wash)",
      },
    ],
    rules: [{ x: strike, label: `strike ${money(strike)}` }],
    lines: [
      { points: payoff, color: "var(--soft)", width: 2 },
      { points: curve, color: "var(--gain)", width: 3 },
    ],
    dots: [
      {
        x: spot,
        y: value,
        color: "var(--gain)",
        label: money(value),
        side: put ? "right" : "left",
      },
    ],
    rows: curve,
    columns: [
      { name: "Share price", format: money },
      { name: "worth today", format: money, color: "var(--gain)" },
      { name: "if used at once", format: money, color: "var(--soft)" },
    ],
  });

  const wait = value - now;
  const flexible = american ? value : pricer.quote(put, 1, spot, strike, ...market)[0];
  figures("figures-option", [
    [
      "Value of waiting",
      money(wait),
      wait < -5e-7
        ? "Below zero, because the money arrives only on the last day"
        : now > 0
          ? `On top of the ${money(now)} from using it at once`
          : "All of it, because using it at once would pay nothing",
    ],
    [
      "Early exercise",
      money(flexible - european),
      american
        ? "What it gains over an option you can use only on the last day"
        : "What it would gain if you could use it before the last day",
    ],
    [
      "Break-even",
      money(put ? strike - value : strike + value),
      `The buyer gains if the share price ends ${put ? "below" : "above"} this`,
    ],
    ["Delta", precise(delta), `${change(delta)} if the share price rises by 1`],
    ["Gamma", precise(gamma), "Change in delta if the share price rises by 1"],
    ["Vega", precise(vega / 100), `${change(vega / 100)} if volatility rises by 1 point`],
    ["Theta", precise(theta / 365), `${change(theta / 365)} with each day that passes`],
    ["Rho", precise(rho / 100), `${change(rho / 100)} if interest rates rise by 1 point`],
  ]);

  showBoundary(c);
  showImplied(c);
}

function showBoundary({ put, american, spot, strike, years, vol, rate, dividend, kind }) {
  const line = american
    ? rows(pricer.exercise_boundary(put, strike, years, vol, rate, dividend, 121), 2)
        .map(([left, at]) => [Math.max(0, 365 * (years - left)), at])
        .reverse()
    : [];
  $("chart-boundary").hidden = !line.length;
  if (!line.length) {
    $("boundary-text").textContent = !american
      ? "A European option can be used only on its last day, so there is nothing to decide. Choose American to see when to exercise."
      : put && rate === 0
        ? "Never before the last day. With no interest to earn on the strike, waiting costs nothing."
        : !put && dividend === 0
          ? "Never before the last day. With no dividends to collect, waiting costs nothing."
          : `Not at any price that matters here. Holding this ${kind} beats exercising it.`;
    return;
  }

  const levels = line.map(([, at]) => at);
  const today = levels[0];
  $("boundary-text").textContent = put
    ? `Once the share price falls to the line. Today that means ${money(today)} or less.`
    : `Once the share price rises to the line. Today that means ${money(today)} or more.`;
  const reach = Math.max(...levels) - Math.min(...levels);
  const min = Math.min(...levels, strike) - 0.25 * reach - 0.01 * strike;
  const max = Math.max(...levels, strike) + 0.25 * reach + 0.01 * strike;
  const days = read("days");
  const edge = put ? min : max;
  draw($("chart-boundary"), {
    x: { min: 0, max: days, label: "Days from now", format: decimals },
    y: { min, max, format: decimals },
    areas: [
      {
        points: line.map(([day, at]) => (put ? [day, edge, at] : [day, at, edge])),
        color: "var(--gain-wash)",
      },
    ],
    rules: spot > min && spot < max ? [{ y: spot, label: "share price now" }] : [],
    lines: [{ points: line, color: "var(--gain)", width: 3 }],
    notes: [
      {
        x: 0.3 * days,
        y: today + (put ? -0.5 : 0.5) * Math.abs(today - edge),
        text: "exercise",
      },
    ],
    rows: line,
    columns: [
      { name: "Day", format: (v) => decimals(v, 0) },
      { name: put ? "or below" : "or above", format: money, color: "var(--gain)" },
    ],
  });
}

function showImplied({ put, american, spot, strike, years, rate, dividend }) {
  const answer = $("implied-text");
  const button = $("use-implied");
  button.hidden = true;
  if (state.market == null) {
    answer.textContent = "Type a price to see the volatility behind it.";
    return;
  }
  try {
    const [vol] = pricer.implied(
      put,
      american,
      spot,
      strike,
      years,
      rate,
      dividend,
      state.market,
    );
    answer.textContent = `A price of ${money(state.market)} means the market expects ${percent(vol)} volatility.`;
    button.hidden = false;
    button.value = Number((100 * vol).toFixed(2));
  } catch (error) {
    answer.textContent = sentence(refusal(error));
  }
}

function showStrategy() {
  const { spot, years, vol, rate, dividend } = contract();
  const { name, text, strikes } = POSITIONS[state.position];
  const levels = strikes.map((_, i) => read(`k${i}`));
  const position = [state.position, ...levels, ...Array(4 - levels.length).fill(0)];
  const market = [years, spot, vol, rate, dividend];
  const [cost, best, worst, chance, delta, gamma, vega, theta, , ...evens] =
    pricer.strategy(...position, ...market);

  const min = Math.min(0.75 * spot, 0.92 * levels[0]);
  const max = Math.max(1.25 * spot, 1.08 * levels.at(-1));
  const curve = rows(pricer.strategy_curve(...position, ...market, min, max, 241), 3);
  const at = (s) => curve.findLast((row) => row[0] <= s)?.[1] ?? curve[0][1];

  const what = `This ${name.toLowerCase()}`;
  const [low, high] = evens.map(money);
  headline(
    evens.length === 2
      ? at((evens[0] + evens[1]) / 2) > 0
        ? `${what} makes money between ${low} and ${high}`
        : `${what} makes money below ${low} or above ${high}`
      : evens.length === 1
        ? `${what} makes money ${at(max) > 0 ? "above" : "below"} ${low}`
        : `${what} ${best > 0 ? "cannot lose" : "cannot make money"} at these prices`,
    `${text} ${cost >= 0 ? `It costs ${money(cost)}` : `You receive ${money(-cost)}`} today.`,
  );

  const results = curve.flatMap(([, end, today]) => [end, today]);
  const [bottom, top] = [Math.min(0, ...results), Math.max(0, ...results)];
  const room = 0.07 * (top - bottom);
  draw($("chart-strategy"), {
    x: { min, max, label: "Share price", format: decimals },
    y: { min: bottom - room, max: top + room, format: decimals },
    legend: [
      { name: "On the last day", color: "var(--ink)" },
      { name: "If the price moved there today", color: "var(--gain)" },
    ],
    areas: [
      {
        points: curve.map(([s, end]) => [s, 0, Math.max(0, end)]),
        color: "var(--gain-wash)",
      },
      {
        points: curve.map(([s, end]) => [s, Math.min(0, end), 0]),
        color: "var(--loss-wash)",
      },
    ],
    rules: [{ x: spot, label: "share price now" }],
    lines: [
      { points: curve.map(([s, , today]) => [s, today]), color: "var(--gain)" },
      { points: curve.map(([s, end]) => [s, end]), color: "var(--ink)" },
    ],
    dots: evens
      .filter((s) => s > min && s < max)
      .map((s, i) => ({
        x: s,
        y: 0,
        color: "var(--ink)",
        label: money(s),
        side: at(s * 1.01) > at(s * 0.99) ? "left" : "right",
      })),
    rows: curve,
    columns: [
      { name: "Share price", format: money },
      { name: "on the last day", format: money, color: "var(--ink)" },
      { name: "today", format: money, color: "var(--gain)" },
    ],
  });

  const limit = (amount) => (Number.isFinite(amount) ? money(amount) : "No limit");
  figures("figures-strategy", [
    cost >= 0
      ? ["Cost", money(cost), "Paid today to open the position"]
      : ["Received", money(-cost), "Paid to you today for taking the risk"],
    ["Largest profit", limit(best), "On the last day"],
    ["Largest loss", limit(worst), "On the last day"],
    ["Chance of profit", percent(chance, 0), "If the assumptions below hold"],
    ["Delta", precise(delta), `${change(delta)} if the share price rises by 1`],
    ["Gamma", precise(gamma), "Change in delta if the share price rises by 1"],
    ["Vega", precise(vega / 100), `${change(vega / 100)} if volatility rises by 1 point`],
    ["Theta", precise(theta / 365), `${change(theta / 365)} with each day that passes`],
  ]);
}

let bookKey; // what the library's current book was read from
let book;

/** Reads the positions, unless nothing changed since the last time. */
function readBook() {
  const market = [read("bookSpot"), read("bookRate") / 100, read("bookDividend") / 100];
  const text = typed("book");
  const key = [text, ...market].join();
  if (key === bookKey) return;
  bookKey = null;
  pricer.write_text(text);
  book = rows(pricer.read_book(...market), 13).map(
    ([kind, american, strike, years, quantity, price, vol, borrowed, ...figures]) => ({
      name:
        kind === 2
          ? "Shares"
          : `${american ? "American" : "European"} ${kind ? "put" : "call"} ${strike}, ${duration(years)}`,
      quantity,
      price,
      vol,
      borrowed,
      figures,
    }),
  );
  bookKey = key;
}

/** An amount for a whole book, where cents matter only when it is small. */
const amount = (value) => (Math.abs(value) >= 1000 ? decimals(value, 0) : money(value));

function showPortfolio() {
  readBook();
  if (!book.length) throw new PricingError("there are no positions under the header");
  const days = read("bookDays");
  const years = days / 365;
  const [vol, loss, average] = pricer.book_risk(years, 0.01);
  if (vol === undefined) {
    throw new PricingError(
      "there is no option among the positions, so nothing shows how much the share moves",
    );
  }
  const spell = { 1: "day", 7: "week" }[days] ?? plural(days, "day");
  headline(
    loss > 0
      ? `A bad ${spell} costs this book ${amount(loss)} or more`
      : `Even a bad ${spell} leaves this book ${amount(-loss)} ahead`,
    `One ${{ 1: "day", 7: "week" }[days] ?? "such period"} in a hundred is that bad if the share price moves at random with ${percent(vol)} volatility. Real markets fall hard more often.`,
  );

  $("grid-name").textContent =
    `Profit in ${plural(days, "day")}, if the share price (across) and volatility (down) change`;
  const [least, most] = [MOVES[0], MOVES.at(-1)].map((move) => 1 + move / 100);
  const profits = SWINGS.flatMap(([swing]) =>
    pricer.book_profits(swing, years, least, most, MOVES.length),
  );
  const top = Math.max(...profits.map(Math.abs)) || 1;
  const digits = top >= 100 ? 0 : top >= 10 ? 1 : 2;
  const large = { notation: "compact", maximumSignificantDigits: 3 };
  profits.forEach((profit, i) => {
    const cell = $(`cell-${i}`).parentElement;
    cell.lastChild.data =
      top < 1e5
        ? decimals(profit, digits)
        : profit.toLocaleString(undefined, large).replace("-", "\u2212");
    cell.className = profit < 0 ? "loss" : "gain";
    cell.style.setProperty("--size", `${55 * Math.sqrt(Math.abs(profit) / top)}%`);
  });

  const totals = [0, 1, 2, 3, 4].map((i) =>
    book.reduce((sum, { figures }) => sum + figures[i], 0),
  );
  const [value, delta, gamma, vega, theta] = totals;
  const trade =
    Math.abs(delta) < 1.5
      ? ""
      : `. ${delta > 0 ? "Selling" : "Buying"} ${decimals(Math.abs(delta), 0)} shares cancels it`;
  figures("figures-portfolio", [
    ["Value", amount(value), "What the positions are worth now"],
    [
      `The worst ${{ 1: "days", 7: "weeks" }[days] ?? "cases"}`,
      amount(-average),
      "The average of the worst one in a hundred",
    ],
    ["Delta", amount(delta), `${change(delta)} if the share price rises by 1${trade}`],
    ["Gamma", precise(gamma), "Change in delta if the share price rises by 1"],
    ["Vega", precise(vega / 100), `${change(vega / 100)} if volatility rises by 1 point`],
    ["Theta", precise(theta / 365), `${change(theta / 365)} with each day that passes`],
  ]);

  const [swing, , words] = SWINGS[Math.floor(state.cell / MOVES.length)];
  const move = MOVES[state.cell % MOVES.length];
  const [total, ...parts] = pricer.book_explained(1 + move / 100, swing, years);
  const price = move
    ? `the share price ${move > 0 ? "rises" : "falls"} by ${Math.abs(move)}%`
    : "the share price stays the same";
  $("causes-text").textContent =
    `If ${price} and ${words} within ${plural(days, "day")}, the book ${total < 0 ? "loses" : "gains"} ${amount(Math.abs(total))}.`;
  let sum = 0;
  const causes = [
    "Share price (delta)",
    "Size of the move (gamma)",
    "Volatility (vega)",
    "Time (theta)",
    "Combined effects",
    "Not explained",
  ].map((name, i) => ({ name, part: parts[i], from: sum, to: (sum += parts[i]) }));
  causes.push({ name: "Total", part: total, from: 0, to: total });
  const ends = causes.map(({ to }) => to);
  const [low, high] = [Math.min(0, ...ends), Math.max(0, ...ends)];
  const at = (x) => (100 * (x - low)) / (high - low || 1);
  $("causes").replaceChildren(
    ...causes.map(({ name, part, from, to }) => {
      const [left, right] = [from, to].sort((a, b) => a - b).map(at);
      const style = `margin-left:${left}%;width:${right - left}%`;
      return element(
        "li",
        { "aria-current": name === "Total" ? "true" : null },
        element("span", {}, name),
        element("i", { style, class: part < 0 ? "loss" : "gain" }),
        element("span", {}, decimals(part, digits)),
      );
    }),
  );

  const line = (name, cells) =>
    element("tr", {}, element("th", {}, name), ...cells.map((c) => element("td", {}, c)));
  const units = [1, 1, 1, 100, 365];
  const numbers = (figures) => figures.map((v, i) => decimals(v / units[i], i ? 2 : 0));
  $("holdings").replaceChildren(
    element(
      "tr",
      {},
      ...["", "Quantity", "Price", "Volatility", "Value", "Delta", "Gamma", "Vega", "Theta"].map(
        (name) => element("th", {}, name),
      ),
    ),
    ...book.map(({ name, quantity, price, vol, borrowed, figures }) =>
      line(name, [
        decimals(quantity),
        money(price),
        vol ? percent(vol) + (borrowed ? "*" : "") : "",
        ...numbers(figures),
      ]),
    ),
    line("Total", ["", "", "", ...numbers(totals)]),
  );
  $("holdings-note").textContent =
    "Vega is per point of volatility, and theta is per day." +
    (book.some((p) => p.borrowed)
      ? " * No volatility explains this price, so the line borrows the volatility of its nearest neighbour."
      : "");
}

/** Runs the hedging experiment, with fewer paths when there is more to do. */
function hedge(every, effort) {
  const { put, spot, strike, years, vol, rate, dividend } = contract();
  const times = Math.max(1, Math.round(read("days") / EVERY[every].gap));
  const paths = Math.round(Math.min(20_000, Math.max(1000, effort / times)));
  const [premium, mean, spread, costs, worst, best, tail, ...results] = pricer.hedge(
    put,
    spot,
    strike,
    years,
    vol,
    rate,
    dividend,
    times,
    read("real") / 100,
    read("cost") / 100,
    paths,
  );
  return { times, premium, mean, spread, costs, worst, best, tail, results };
}

/** Rounds up to 1, 1.5, 2, 3, 5 or 7.5 times a power of ten. */
function roundUp(value) {
  const power = 10 ** Math.floor(Math.log10(value));
  return power * ([1, 1.5, 2, 3, 5, 7.5].find((m) => m * power >= value) ?? 10);
}

async function showHedging(run) {
  drawHedging(hedge(state.every, 2e5));
  // Once the inputs settle, use more paths and try every frequency.
  if (!(await pause(run, 200))) return;
  const all = [];
  for (const every of Object.keys(EVERY)) {
    all.push({ every, ...hedge(every, 1e6) });
    if (!(await pause(run))) return;
  }
  drawHedging(all.find(({ every }) => every === state.every));
  const widest = Math.max(...all.map((h) => h.spread));
  $("frequencies").replaceChildren(
    ...all.map(({ every, spread, mean }) =>
      element(
        "li",
        { "aria-current": every === state.every ? "true" : null },
        element("span", {}, EVERY[every].name),
        element("i", { style: `width:${(100 * spread) / widest}%` }),
        element("span", {}, `error ${money(spread)}, average ${money(mean)}`),
      ),
    ),
  );
}

function drawHedging(r) {
  const { put, spot, strike, years, vol, rate, dividend, kind } = contract();
  headline(
    `Hedged ${EVERY[state.every].text}, 9 results in 10 fall between ${money(r.worst)} and ${money(r.best)}`,
    `You sell the European ${kind} for ${money(r.premium)}, expecting ${percent(vol)} volatility, and hold shares against it. The market delivers ${percent(read("real") / 100)}.`,
  );

  // Wide enough for a weekly hedge, so that hedging more often looks narrower.
  const vega = pricer.quote(put, 0, spot, strike, years, vol, rate, dividend)[4];
  const weekly = 0.89 * vega * vol * Math.sqrt(Math.min(1, 7 / read("days")));
  const reach = roundUp(Math.max(3.5 * weekly, Math.abs(r.mean) + 2.5 * r.spread, 1e-6));
  const count = 60;
  const size = (2 * reach) / count;
  const bars = Array.from({ length: count }, (_, i) => ({
    from: i * size - reach,
    to: (i + 1) * size - reach,
    value: 0,
    color: i < count / 2 ? "var(--loss)" : "var(--gain)",
  }));
  for (const result of r.results) {
    const i = Math.floor((result + reach) / size);
    bars[Math.min(count - 1, Math.max(0, i))].value += 1 / r.results.length;
  }
  const top = 1.15 * Math.max(...bars.map(({ value }) => value));
  const inside = (v) => Math.min(reach, Math.max(-reach, v));
  draw($("chart-hedging"), {
    x: { min: -reach, max: reach, label: "Profit or loss at the end", format: decimals },
    y: { min: 0, max: top, format: percentAxis },
    legend: [
      { name: "Loss", color: "var(--loss)", area: true },
      { name: "Profit", color: "var(--gain)", area: true },
      { name: "9 results in 10", color: "var(--grey-wash)", area: true },
    ],
    areas: [
      {
        points: [r.worst, r.best].map((v) => [inside(v), 0, top]),
        color: "var(--grey-wash)",
      },
    ],
    bars,
    rows: bars.map(({ from, to, value }) => [(from + to) / 2, value]),
    columns: [
      {
        name: "From",
        format: (v) =>
          v < size - reach
            ? `${money(size - reach)} down`
            : v > reach - size
              ? `${money(reach - size)} up`
              : `${money(v - size / 2)} to ${money(v + size / 2)}`,
      },
      { name: "of results", format: (v) => percent(v), mark: false },
    ],
  });

  const gap = read("real") - 100 * vol;
  figures("figures-hedging", [
    [
      "Average result",
      money(r.mean),
      Math.abs(gap) < 0.05
        ? "The premium pays for the hedge, so on average only trading costs are left"
        : gap > 0
          ? "The market moved more than the premium paid for"
          : "The market moved less than the premium paid for",
    ],
    ["Typical error", money(r.spread), "Standard deviation of the result"],
    [
      "Trading costs",
      money(r.costs),
      `Average over ${plural(r.times, "trade")}, plus closing out`,
    ],
    ["Worst 5%", money(r.tail), "Average of the worst result in every 20"],
  ]);
}

const EXPIRIES = [
  { name: "1 month", years: 1 / 12, color: "var(--step-1)" },
  { name: "6 months", years: 0.5, color: "var(--step-2)" },
  { name: "2 years", years: 2, color: "var(--step-3)" },
];

function showSmile() {
  const [v0, theta] = [read("v0"), read("theta")].map((v) => (v / 100) ** 2);
  const model = [v0, read("kappa"), theta, read("xi") / 100, read("rho") / 100];
  const strikes = Array.from({ length: 41 }, (_, i) => 60 + 2 * i);
  const curves = EXPIRIES.map(({ years }) => {
    const found = new Map(rows(pricer.smile(...model, years, 60, 140, 41), 2));
    return strikes.map((k) => found.get(k) ?? NaN);
  });
  const table = strikes.map((k, i) => [k, ...curves.map((c) => c[i])]);

  const at = (k) => curves[1][strikes.indexOf(k)];
  const [low, middle, high] = [at(80), at(100), at(120)];
  const points = (v) => `${decimals(100 * v, 0)}%`;
  const near = 0.005;
  const title = !(low && high)
    ? "Far strikes are worth too little to have a volatility"
    : low - middle > near && high - middle > near
      ? `Far strikes carry more volatility: ${points((low + high) / 2)} against ${points(middle)}`
      : low - high > near
        ? `Low strikes carry ${points(low)} volatility, high strikes ${points(high)}`
        : high - low > near
          ? `High strikes carry ${points(high)} volatility, low strikes ${points(low)}`
          : `Every strike carries about ${points(middle)} volatility`;
  headline(
    title,
    "For six-month options with strikes 20% below and above the share price. Real option prices show the same patterns, which a single volatility cannot explain.",
  );

  const top = Math.max(
    0.4,
    Math.ceil(10 * Math.max(...curves.flat().filter(Number.isFinite))) / 10,
  );
  draw($("chart-smile"), {
    x: {
      min: 60,
      max: 140,
      label: "Strike, with the share price at 100",
      format: decimals,
    },
    y: { min: 0, max: top, format: percentAxis },
    legend: EXPIRIES,
    lines: curves.map((curve, i) => ({
      points: strikes.map((k, j) => [k, curve[j]]).filter(([, v]) => Number.isFinite(v)),
      color: EXPIRIES[i].color,
      width: 3,
    })),
    rows: table,
    columns: [
      { name: "Strike", format: (v) => decimals(v, 0) },
      ...EXPIRIES.map(({ name, color }) => ({ name, color, format: (v) => percent(v) })),
    ],
  });
  showDensity(model, middle);
}

function showDensity(model, vol) {
  const chances = rows(pricer.density(...model, 0.5, 40, 160, 61), 5);
  const [, , , fall, flatFall] = chances.find(([level]) => level === 80);
  const chance = (v) => percent(Math.max(0, v), 1);
  $("density-text").textContent =
    `Option prices imply a chance for every final share price. A fall of more than 20% in six months has a chance of ${chance(fall)} here, against ${chance(flatFall)} if volatility stayed at ${percent(vol)}.`;
  const top = 1.08 * Math.max(...chances.flatMap(([, a, b]) => [a, b]));
  draw($("chart-density"), {
    x: { min: 40, max: 160, label: "Share price in six months", format: decimals },
    y: { min: 0, max: top, format: percentAxis },
    legend: [
      { name: "With the smile", color: "var(--gain)" },
      { name: "With one volatility", color: "var(--soft)" },
    ],
    areas: [{ points: chances.map(([s, v]) => [s, 0, v]), color: "var(--gain-wash)" }],
    rules: [{ x: 100, label: "share price now" }],
    lines: [
      { points: chances.map(([s, , v]) => [s, v]), color: "var(--soft)", width: 2 },
      { points: chances, color: "var(--gain)", width: 3 },
    ],
    rows: chances.map((row) => row.slice(0, 3)),
    columns: [
      { name: "Within 1 of", format: (v) => decimals(v, 0) },
      { name: "with the smile", format: chance, color: "var(--gain)" },
      { name: "with one volatility", format: chance, color: "var(--soft)" },
    ],
  });
}

function showQuotes() {
  const spot = read("chainSpot");
  const [rate, dividend] = [read("chainRate") / 100, read("chainDividend") / 100];
  pricer.write_text(typed("chain"));
  const quotes = rows(pricer.read_chain(spot, rate, dividend), 6).map(
    ([put, strike, years, price, vol, role]) => ({
      ...{ put, strike, years, price, vol },
      used: role === 0,
      spare: role === 1,
      wrong: role === 2,
    }),
  );
  if (!quotes.length) throw new PricingError("there are no quotes under the header");

  let problem = "";
  let gaps = [];
  try {
    pricer.fit_chain(spot, rate, dividend);
    gaps = rows(pricer.surface_arbitrage(), 3);
    for (const quote of quotes) {
      const { strike, years } = quote;
      quote.fitted = pricer.surface_curve(years, strike, strike, 1)[1];
    }
  } catch (error) {
    problem = refusal(error);
  }

  const parity = readRates(spot);
  const good = quotes.filter((q) => Number.isFinite(q.vol));
  const used = quotes.filter((q) => q.used);
  const expiries = [...new Set(quotes.map((q) => q.years))].sort((a, b) => a - b);
  const off = used.map((q) => 100 * Math.abs(q.vol - q.fitted)).sort((a, b) => a - b);
  // Volatility points between a call and its put, for the pair in the middle.
  const twin = (q) =>
    good.find((p) => p.put && p.strike === q.strike && p.years === q.years);
  const apart = good
    .filter((q) => !q.put && twin(q))
    .map((q) => 100 * Math.abs(q.vol - twin(q).vol))
    .sort((a, b) => a - b);
  const typical = apart[Math.floor(apart.length / 2)] ?? 0;
  let summary = "The volatility behind each price, and a smooth curve for each expiry.";
  if (typical > 0.5 && !parity.entered) {
    summary = `Calls and puts disagree by about ${decimals(typical, 1)} points of volatility.`;
    if (parity.inputs) {
      summary += ` They agree best with an interest rate of ${parity.rate} and a dividend yield of ${parity.dividend}.`;
    }
  } else if (apart.length) {
    summary += " Where a call and a put agree, the dot sits inside the ring.";
  }
  headline(
    problem
      ? `${plural(quotes.length, "quote")} read, but no curve fits yet`
      : `${expiries.length > 1 ? "The curves come" : "The curve comes"} within ${decimals(off[Math.ceil(0.9 * off.length) - 1], 2)} points of 9 quotes in 10`,
    problem ? sentence(problem) : summary,
  );
  showRates(parity);

  const strikes = quotes.map((q) => q.strike);
  const reach = Math.max(...strikes) - Math.min(...strikes) || 0.1 * strikes[0];
  const [min, max] = [
    Math.min(...strikes) - 0.04 * reach,
    Math.max(...strikes) + 0.04 * reach,
  ];
  const curves = expiries.map((years) =>
    problem ? [] : rows(pricer.surface_curve(years, min, max, 61), 2),
  );
  const levels = [...good.map((q) => q.vol), ...curves.flat().map(([, v]) => v)];
  const [least, most] = [Math.min(...levels), Math.max(...levels)];
  const room = 0.08 * (most - least) + 0.002;
  const place = $("chart-quotes");
  while (place.children.length > expiries.length) place.lastChild.remove();
  while (place.children.length < expiries.length) {
    place.append(element("figure", {}, element("figcaption")));
  }
  expiries.forEach((years, i) => {
    const figure = place.children[i];
    figure.querySelector("figcaption").textContent = duration(years);
    const here = good.filter((q) => q.years === years);
    const levels = [...new Set(here.map((q) => q.strike))].sort((a, b) => a - b);
    const at = (strike) => here.filter((q) => q.strike === strike);
    draw(figure, {
      x: { min, max, label: "Strike", format: decimals },
      y: { min: Math.max(0, least - room), max: most + room, format: percentAxis },
      lines: [{ points: curves[i], color: "var(--gain)" }],
      // The faint ones first, so that the others end up on top.
      dots: here
        .toSorted((a, b) => b.spare - a.spare || a.put - b.put)
        .map(({ strike, vol, put, spare, wrong }) => ({
          x: strike,
          y: vol,
          color: wrong ? "var(--loss)" : spare ? "var(--faint)" : "var(--ink)",
          ring: put,
        })),
      rows: levels.map((strike) => [
        strike,
        at(strike).find((q) => !q.put)?.vol,
        at(strike).find((q) => q.put)?.vol,
        at(strike)[0].fitted,
      ]),
      columns: [
        { name: "Strike", format: money },
        { name: "call", format: (v) => percent(v, 2), mark: false },
        { name: "put", format: (v) => percent(v, 2), mark: false },
        { name: "fitted", format: (v) => percent(v, 2), color: "var(--gain)" },
      ],
    });
  });

  $("spare-key").hidden = !quotes.some((q) => q.spare);
  $("wrong-key").hidden = !good.some((q) => q.wrong);
  const wrong = quotes.filter((q) => q.wrong);
  const checks = wrong.slice(0, 4).map(({ put, strike, years, price, vol, fitted }) => {
    const name = `the ${money(strike)} ${put ? "put" : "call"} in ${duration(years)}`;
    return Number.isFinite(vol)
      ? `The price of ${name} looks old or wrong, so it is left out: ${money(price)} means ${percent(vol)} volatility, and the curve says ${percent(fitted)}.`
      : `No volatility explains ${money(price)} for ${name}, so it is left out.`;
  });
  if (wrong.length > 4)
    checks.push(`The same goes for ${plural(wrong.length - 4, "other quote")}.`);
  if (!wrong.length) checks.push("No price looks old or wrong.");
  // Where neither of the two is known to be wrong.
  const odd = parity.odd.filter(
    ([strike, years]) => !wrong.some((q) => q.strike === strike && q.years === years),
  );
  for (const [strike, years, gap] of odd.slice(0, 4)) {
    checks.push(
      `The call or the put at ${money(strike)} in ${duration(years)} looks wrong. Together they are ${money(Math.abs(gap))} out of line with the other strikes.`,
    );
  }
  if (odd.length > 4)
    checks.push(`The same goes for ${plural(odd.length - 4, "other pair")}.`);
  for (const [strike, near, far] of gaps) {
    checks.push(
      far
        ? `Near ${money(strike)}, options for ${duration(far)} are too cheap beside those for ${duration(near)}: buying one and selling the other would be free money.`
        : `The curve for ${duration(near)} bends too sharply near ${money(strike)}: a butterfly there would cost less than nothing.`,
    );
  }
  if (!problem && !gaps.length) {
    checks.push(
      "The curves offer no free money: no butterfly or calendar spread has a price below zero.",
    );
  }
  $("quote-checks").replaceChildren(...checks.map((text) => element("li", {}, text)));

  const [strike, days] = [read("gapStrike"), read("gapDays")];
  if (problem) {
    $("gap-text").textContent = "This needs fitted curves.";
    return;
  }
  const years = days / 365;
  const vol = pricer.surface_curve(years, strike, strike, 1)[1];
  const [call, put] = [0, 1].map(
    (kind) => pricer.quote(kind, 0, spot, strike, years, vol, rate, dividend)[0],
  );
  const known =
    strike >= Math.min(...strikes) &&
    strike <= Math.max(...strikes) &&
    years >= expiries[0] &&
    years <= expiries.at(-1);
  $("gap-text").textContent =
    `At ${percent(vol)} volatility, the call is worth ${money(call)} and the put ${money(put)}.` +
    (known ? "" : " This lies outside the quotes, so treat it as a guess.");
}

/** The rates that calls and puts agree on, and the pairs that are out of line. */
function readRates(spot) {
  let found, odd;
  try {
    found = rows(pricer.chain_parity(spot), 6);
    odd = rows(pricer.chain_suspects(spot), 3);
  } catch (error) {
    return { problem: refusal(error), odd: [] };
  }
  const [[, , , ...all], ...expiries] = found;
  const inputs = ["chainRate", "chainDividend"];
  const best = all.slice(0, 2).map((v) => Number((100 * v).toFixed(2)) + 0);
  const [rate, dividend] = best.map((v) => percent(v / 100, 2));
  const possible = inputs.every(
    (key, i) => best[i] >= FIELDS[key].low && best[i] <= FIELDS[key].high,
  );
  return {
    rate,
    dividend,
    error: all[2],
    expiries,
    odd,
    // Whether these are the rates in the inputs, and what to change them to.
    entered: inputs.every((key, i) => percent(read(key) / 100, 2) === [rate, dividend][i]),
    inputs: possible && Object.fromEntries(inputs.map((key, i) => [key, best[i]])),
  };
}

function showRates({ problem, rate, dividend, error, expiries, entered, inputs }) {
  const [text, button, table] = [$("rates-text"), $("use-rates"), $("rates")];
  button.hidden = !inputs;
  button.value = JSON.stringify(inputs);
  table.hidden = $("rates-note").hidden = Boolean(problem);
  if (problem) {
    text.textContent = `These quotes cannot tell. ${sentence(problem)}`;
    return;
  }
  text.textContent =
    `These quotes fit best with an interest rate of ${rate} and a dividend yield of ${dividend}` +
    (Number.isFinite(error) ? `, give or take ${decimals(100 * error, 2)} points.` : ".") +
    (entered
      ? " Those are the rates entered."
      : ` The rates entered are ${percent(read("chainRate") / 100, 2)} and ${percent(read("chainDividend") / 100, 2)}.`);

  const names = [
    "Expiry",
    "Pairs",
    "Forward price",
    "Interest rate",
    "Dividend yield",
    "Give or take",
  ];
  const cells = (kind, texts) => texts.map((text) => element(...kind, text));
  table.replaceChildren(
    element("tr", {}, ...cells(["th", { scope: "col" }], names)),
    ...expiries.map(([years, pairs, forward, rate, dividend, error]) =>
      element(
        "tr",
        {},
        element("th", { scope: "row" }, duration(years)),
        ...cells(
          ["td", {}],
          [
            String(pairs),
            money(forward),
            percent(rate, 2),
            percent(dividend, 2),
            Number.isFinite(error) ? percent(error, 2) : "unknown",
          ],
        ),
      ),
    ),
  );
}

async function showMethods(run) {
  const c = contract();
  const inputs = [
    c.put,
    c.american,
    c.spot,
    c.strike,
    c.years,
    c.vol,
    c.rate,
    c.dividend,
  ];
  const [exact] = pricer.quote(...inputs);
  const results = [];
  for (const method of METHODS.keys()) {
    const start = performance.now();
    let answer;
    try {
      answer = pricer.price_by(method, ...inputs);
    } catch (error) {
      // The other methods can still have a price.
      results.push({ method, problem: refusal(error) });
      continue;
    }
    // Browsers round their clocks, some to 100 ms, so repeat the quick ones.
    let times = 1;
    while (times < 1000 && performance.now() - start < 4) {
      pricer.price_by(method, ...inputs);
      times++;
    }
    const time = (performance.now() - start) / times;
    results.push({ method, value: answer[0], error: answer[1], time });
    if (!(await pause(run))) return;
  }

  const priced = results.filter((r) => !r.problem);
  const simulated = results.at(-1);
  const values = priced.map((r) => r.value);
  const spread = Math.max(...values) - Math.min(...values);
  headline(
    `${["", "", "Two", "Three", "Four", "Five"][priced.length]} methods agree to within ${money(spread)}`,
    `The same ${c.style} ${c.kind}, priced independently each time. The times are from your device.`,
  );
  const half = Math.max(
    1e-9,
    ...priced.map((r) => 1.1 * (Math.abs(r.value - exact) + 2 * r.error)),
  );
  const at = (value) => 50 + (48 * (value - exact)) / half;
  const digits = Math.max(2, Math.min(8, Math.ceil(1 - Math.log10(spread || 1e-6))));
  $("chart-methods").replaceChildren(
    ...results.map(({ method, value, error, time, problem }) => {
      const [name, detail] = METHODS[method][c.american ? 1 : 0];
      if (problem) {
        return element(
          "li",
          {},
          element("b", {}, name),
          element("span", { class: "price" }, "no price"),
          element("small", {}, sentence(problem)),
        );
      }
      const range = `left:${at(value - 1.96 * error)}%;width:${(48 * 3.92 * error) / half}%`;
      return element(
        "li",
        {},
        element("b", {}, name),
        element("span", { class: "price" }, decimals(value, digits)),
        element(
          "div",
          { class: "track" },
          ...(error ? [element("u", { style: range })] : []),
          element("i", { style: `left:${at(value)}%` }),
        ),
        element("small", {}, detail),
        element("small", {}, `${time < 0.1 ? "under 0.1" : decimals(time, 1)} ms`),
      );
    }),
  );
  $("methods-note").textContent =
    `Each line covers a price range of ${money((2 * half) / 0.96)}. The shaded bar is the 95% range of the simulation’s random error.` +
    (c.american && exact - simulated.value > Math.max(simulated.error, 1e-6 * exact)
      ? " With only 50 dates to exercise on, the simulation sits a little low."
      : "");
  showConvergence(inputs);
}

function showConvergence(inputs) {
  const [accurate, ...rest] = pricer.convergence(...inputs, 10, 120);
  // The Leisen-Reimer tree always has an odd number of steps.
  const prices = rows(rest, 3).map(([n, crr, lr]) => [n, crr, n % 2 ? lr : NaN]);
  const line = (i) =>
    prices.map((row) => [row[0], row[i]]).filter(([, v]) => Number.isFinite(v));
  const errors = [...line(1), ...line(2)].map(([, v]) => Math.abs(v - accurate));
  $("chart-convergence").hidden = !errors.length;
  const room = 1.15 * (Math.max(0, ...errors) || 0.01);
  draw($("chart-convergence"), {
    x: { min: 10, max: 120, label: "Steps", format: decimals },
    y: { min: accurate - room, max: accurate + room, format: decimals },
    legend: [
      { name: "Cox-Ross-Rubinstein", color: "var(--soft)" },
      { name: "Leisen-Reimer", color: "var(--gain)" },
    ],
    lines: [
      { points: line(1), color: "var(--soft)", width: 1.5 },
      { points: line(2), color: "var(--gain)", width: 3 },
    ],
    rows: prices,
    columns: [
      { name: "Steps", format: (v) => decimals(v, 0) },
      {
        name: "Cox-Ross-Rubinstein",
        format: (v) => decimals(v, 4),
        color: "var(--soft)",
      },
      { name: "Leisen-Reimer", format: (v) => decimals(v, 4), color: "var(--gain)" },
    ],
  });
}

const SHOW = {
  option: showOption,
  strategy: showStrategy,
  portfolio: showPortfolio,
  hedging: showHedging,
  smile: showSmile,
  quotes: showQuotes,
  methods: showMethods,
};

// ---------------------------------------------------------------- Running

let waiting;
function refresh() {
  $("main").setAttribute("aria-busy", "true");
  waiting ??= requestAnimationFrame(() => {
    waiting = null;
    update();
  });
}

let runs = 0;
/** Lets the page respond during slow work. False once the inputs have moved on. */
async function pause(run, milliseconds = 0) {
  await new Promise((next) => setTimeout(next, milliseconds));
  return run === runs;
}

async function update() {
  const run = ++runs;
  $("main").setAttribute("aria-busy", "true");
  showInputs();
  try {
    localStorage.setItem("options-lab", JSON.stringify(state));
  } catch {
    // Without storage the inputs are simply not remembered.
  }
  $("main").classList.remove("broken");
  try {
    await SHOW[view](run);
  } catch (error) {
    $("main").classList.add("broken");
    headline(
      { quotes: "Those quotes can’t be read", portfolio: "That book can’t be read" }[
        view
      ] ?? "That can’t be priced",
      sentence(error.message),
    );
    refusal(error);
  } finally {
    if (run === runs) $("main").removeAttribute("aria-busy");
  }
}

function openView() {
  const name = location.hash.slice(1);
  view = name in SHOW ? name : "option";
  for (const part of document.querySelectorAll("[data-view]")) {
    part.hidden = !part.dataset.view.split(" ").includes(view);
  }
  for (const link of $("nav").children) {
    const here = link.hash === `#${view}`;
    if (here) {
      link.setAttribute("aria-current", "page");
      const { offsetLeft, offsetWidth } = link;
      $("nav").scrollLeft = offsetLeft - ($("nav").clientWidth - offsetWidth) / 2;
    } else {
      link.removeAttribute("aria-current");
    }
  }
  $("strike")
    .closest(".field")
    .classList.toggle("unused", view === "strategy");
  update();
}

function restore() {
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem("options-lab")) ?? {};
  } catch {
    // Nothing usable was stored.
  }
  for (const [key, value] of Object.entries(saved)) {
    const { low = -Infinity, high = Infinity } = FIELDS[key] ?? {};
    const fits = typeof value === "number" && value >= low && value <= high;
    if (!(key in DEFAULTS)) continue;
    if (value === null ? DEFAULTS[key] === null : fits) state[key] = value;
  }
  if (saved.every in EVERY) state.every = saved.every;
  for (const box of Object.keys(samples)) {
    if (typeof saved[box] === "string") state[box] = saved[box];
  }
  for (const name of ["put", "american", "position", "cell"]) {
    if (!$(`${name}-${state[name]}`)) state[name] = DEFAULTS[name];
  }
}

async function start() {
  const names = ["options_pricer.wasm", "sample_chain.csv", "sample_book.csv"];
  const files = names.map(async (name) => {
    const response = await fetch(new URL(name, import.meta.url));
    if (!response.ok) throw new Error(`${name}: ${response.status}`);
    return response;
  });
  const [engine, quotes, positions] = await Promise.all(files);
  pricer = await loadPricer(await engine.arrayBuffer());
  samples.chain = (await quotes.text()).trim();
  samples.book = (await positions.text()).trim();

  addChoices("put", "put", [
    [0, "Call"],
    [1, "Put"],
  ]);
  addChoices("american", "american", [
    [1, "American"],
    [0, "European"],
  ]);
  addChoices(
    "positions",
    "position",
    POSITIONS.map(({ name }, i) => [i, name]),
  );
  addChoices(
    "every",
    "every",
    Object.entries(EVERY).map(([key, { name }]) => [key, name]),
  );
  addFields("contract", ["spot", "strike", "days", "vol", "rate", "dividend"]);
  addFields("market-fields", ["market"]);
  addFields("strikes", ["k0", "k1", "k2", "k3"]);
  addFields("hedging-fields", ["real", "cost"]);
  addFields("smile-fields", ["v0", "theta", "kappa", "xi", "rho"]);
  addFields("book-fields", ["bookSpot", "bookRate", "bookDividend", "bookDays"]);
  addFields("quotes-fields", ["chainSpot", "chainRate", "chainDividend"]);
  addFields("gap-fields", ["gapStrike", "gapDays"]);
  addGrid();
  for (const [name, values] of Object.entries(PRESETS)) {
    const button = element("button", { type: "button" }, name);
    button.addEventListener("click", () => {
      Object.assign(state, values);
      refresh();
    });
    $("presets").append(button);
  }

  restore();
  $("main").hidden = false;
  $("main").addEventListener("input", onInput);
  $("main").addEventListener("focusout", refresh);
  $("inputs").addEventListener("submit", (event) => event.preventDefault());
  const onClick = (id, action) =>
    $(id).addEventListener("click", () => {
      action();
      refresh();
    });
  onClick("centre", centre);
  for (const box of Object.keys(samples)) {
    onClick(`sample-${box}`, () => {
      const inputs = Object.entries(DEFAULTS).filter(([key]) => key.startsWith(box));
      Object.assign(state, Object.fromEntries(inputs));
    });
  }
  onClick("reset", () => Object.assign(state, DEFAULTS));
  onClick("use-rates", () => Object.assign(state, JSON.parse($("use-rates").value)));
  onClick("use-implied", () => {
    state.vol = Number($("use-implied").value);
  });
  addEventListener("hashchange", openView);
  const form = $("inputs");
  const height = new ResizeObserver(() =>
    form.style.setProperty("--form-height", `${form.offsetHeight}px`),
  );
  height.observe(form);
  openView();
}

start().catch((error) => {
  headline(
    "The pricing engine did not load",
    `Reload the page to try again. (${error.message})`,
  );
});
