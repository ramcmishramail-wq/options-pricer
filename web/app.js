import { draw, element, roundStep } from "./chart.js";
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
  chainDays: null,
  chainSpot: null,
  chainRate: null,
  chainDividend: null,
  gapStrike: null,
  gapDays: null,
  endExpiry: 0,
  endLow: null,
  endHigh: null,
  quoted: 4,
  q0: null,
  q1: null,
  q2: null,
  q3: null,
};
const state = { ...DEFAULTS };
let view = "option";
let pricer;
const samples = {}; // the text shown in each box until someone types there
let exchangeTables; // the other sample of quotes, for two expiries

// `at` has the usual strikes as multiples of the share price. With quotes, `among`
// picks them from the share price and the two ends of the likely range, and `needs`
// says which options each strike must have: 0 is a call and 1 a put.
const POSITIONS = [
  {
    name: "Straddle",
    strikes: ["Strike"],
    at: [1],
    needs: [[0, 1]],
    among: (low, now) => [now],
    text: "Buy a call and a put at the same strike. It pays when the price moves far, either way.",
  },
  {
    name: "Strangle",
    strikes: ["Put strike", "Call strike"],
    at: [0.95, 1.05],
    needs: [[1], [0]],
    among: (low, now, high) => [low, high],
    text: "Buy a put below the price and a call above it. It is cheaper than a straddle, but the price must move further.",
  },
  {
    name: "Bull call spread",
    strikes: ["Call bought", "Call sold"],
    at: [1, 1.1],
    needs: [[0], [0]],
    among: (low, now, high) => [now, high],
    text: "Buy a call and sell a higher one. The sale cuts the cost and caps the profit.",
  },
  {
    name: "Butterfly",
    strikes: ["Low call bought", "Two calls sold", "High call bought"],
    at: [0.9, 1, 1.1],
    needs: [[0], [0], [0]],
    among: (low, now, high) => [now - (high - low) / 2, now, now + (high - low) / 2],
    text: "Buy a low and a high call, and sell two in the middle. It pays when the price ends near the middle.",
  },
  {
    name: "Iron condor",
    strikes: ["Put bought", "Put sold", "Call sold", "Call bought"],
    at: [0.85, 0.95, 1.05, 1.15],
    needs: [[1], [1], [0], [0]],
    among: (low, now, high) => [
      low - (high - low) / 4,
      low,
      high,
      high + (high - low) / 4,
    ],
    text: "Sell a put and a call around the price, and buy one of each further out as protection. It pays when the price stays put.",
  },
  {
    name: "Covered call",
    strikes: ["Call sold"],
    at: [1.05],
    needs: [[0]],
    among: (low, now, high) => [high],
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
    [
      "Exercise boundary",
      "Finds when to exercise, then prices that. The most accurate here",
    ],
  ],
  same("Leisen-Reimer tree", "501 up-or-down steps, centred on the strike"),
  same("Cox-Ross-Rubinstein tree", "501 up-or-down steps, the textbook version"),
  same(
    "Finite differences",
    "The pricing equation on a grid of 800 prices and 400 dates",
  ),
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
  chainDays: {
    label: "Days left",
    low: 0.1,
    high: 3650,
    optional: true,
    help: () =>
      read("chainDays")
        ? among() && "For the table on top"
        : `The table ${among()}does not say when its options expire.`,
  },
  // These follow the quotes until someone types there.
  chainSpot: {
    ...price,
    slide: null,
    label: "Share price",
    optional: true,
    follow: () => openChain().spot,
    tidy: (value) => value.toPrecision(5),
    help: () => origin("chainSpot"),
  },
  chainRate: {
    ...percentage,
    low: -50,
    label: "Interest rate",
    optional: true,
    follow: () => openChain().rate,
    tidy: (value) => value.toFixed(2),
    help: () => origin("chainRate"),
  },
  chainDividend: {
    ...percentage,
    low: -50,
    label: "Dividend yield",
    optional: true,
    follow: () => openChain().dividend,
    tidy: (value) => value.toFixed(2),
    help: () => origin("chainDividend"),
  },
  endLow: {
    ...price,
    slide: null,
    label: "Between",
    optional: true,
    follow: () => likelyRange()[0],
  },
  endHigh: {
    ...price,
    slide: null,
    label: "And",
    optional: true,
    follow: () => likelyRange()[1],
  },
  gapStrike: {
    ...price,
    slide: null,
    label: "Strike",
    optional: true,
    follow: () => openChain().gapStrike,
  },
  gapDays: {
    label: "Days left",
    low: 0.1,
    high: 3650,
    optional: true,
    follow: () => openChain().gapDays,
  },
};

const read = (key) => state[key] ?? FIELDS[key].follow?.() ?? null;
/** Labels, notes and the ends of sliders can depend on other inputs. */
const current = (value) => (typeof value === "function" ? value() : value);

function addFields(place, keys) {
  for (const key of keys) {
    const { unit, slide } = FIELDS[key];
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
      element("small", { id: `${key}-note` }),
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

function addMenus(place, menus) {
  for (const [id, name] of menus) {
    const box = element("div", { class: "box" }, element("select", { id, name }));
    $(place).append(
      element("div", { class: "field" }, element("label", { for: id }), box),
    );
  }
}

/** Gives a menu its label and its choices, or hides it if there is no label. */
function showMenu(id, label, options, chosen) {
  const menu = $(id);
  menu.closest(".field").hidden = !label;
  if (!label) return;
  menu.closest(".field").querySelector("label").textContent = label;
  const text = JSON.stringify(options);
  if (menu.dataset.options !== text) {
    menu.dataset.options = text;
    menu.replaceChildren(
      ...options.map(([value, name]) => element("option", { value }, name)),
    );
  }
  menu.value = chosen;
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
      const input = element("input", {
        type: "radio",
        name: "cell",
        value,
        id: `cell-${value}`,
      });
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
    if (input.closest("[data-view][hidden]")) continue;
    const text = current(field.label);
    input.closest(".field").hidden = !text;
    if (!text) continue;
    input.closest(".field").querySelector("label").textContent = text;
    const value = read(key);
    if (document.activeElement !== input) {
      const tidy = (state[key] == null && field.tidy) || ((v) => v.toPrecision(10));
      input.value = value == null ? "" : Number(tidy(value));
      complain(key, "");
    }
    if (slider) {
      const [min, max, step] = current(field.slide);
      Object.assign(slider, { min, max, step });
      slider.value = value;
      slider.setAttribute("aria-label", `${text} slider`);
    }
  }
  for (const name of ["put", "american", "position", "every", "cell", "quoted"]) {
    $(`${name}-${state[name]}`).checked = true;
  }
  for (const [box, sample] of Object.entries(samples)) {
    if (document.activeElement !== $(box)) $(box).value = state[box] ?? sample;
  }
  if (view === "quotes") {
    $("days-fields").hidden = !openChain().undated;
    $("more-expiries").hidden = !complete();
  }
}

function complain(key, problem) {
  $(key).setAttribute("aria-invalid", Boolean(problem));
  $(`${key}-note`).textContent = problem || (current(FIELDS[key].help) ?? "");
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
    state[key] = empty ? null : value;
    complain(key, "");
    if (key === "chainDays")
      $("chain-expiry").value = $("chain-expiry-note").textContent = "";
    if (key === "spot" && target.type === "number" && value !== state.base) {
      state.base = value;
      state.market = null;
    }
  } else if (key in samples) {
    state[key] = target.value;
  } else if (target.name in state) {
    const { value } = target;
    const strike = STRIKES.indexOf(target.name);
    if (strike >= 0) chooseStrike(strike, Number(value));
    else state[target.name] = target.name === "every" ? value : Number(value);
    if (target.name === "position") centre();
    if (target.name === "quoted") for (const key of STRIKES) state[key] = null;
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

/** A price without needless decimals: 23,300 or 102.50. */
const level = (strike) =>
  Number.isInteger(strike) ? decimals(strike, 0) : money(strike);
/** A share price that comes out of a calculation: 25,266 or 112.39. */
const place = (price) => (price >= 1e4 ? decimals(price, 0) : money(price));
const percent = (value, digits = 1) => `${decimals(100 * value, digits)}%`;
const percentAxis = (value, digits) => percent(value, Math.max(0, digits - 2));
/** A chance in whole percents, except when it is almost none or certain. */
const chance = (v) => {
  if (v < 0.001) return "under 0.1%";
  if (v > 0.999) return "over 99.9%";
  return percent(v, v < 0.01 || v > 0.99 ? 1 : 0);
};
const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;
const sentence = (text) => text[0].toUpperCase() + text.slice(1) + ".";
/** The library's reason for refusing an input. Any other error is a bug. */
function refusal(error) {
  if (error instanceof PricingError) return error.message;
  throw error;
}
/** What a calculation gives, or null and the reason why it gives nothing. */
function attempt(calculate) {
  try {
    return [calculate(), ""];
  } catch (error) {
    return [null, refusal(error)];
  }
}
const change = (value) => `${value >= 0 ? "Gains" : "Loses"} ${money(Math.abs(value))}`;

/** Four key figures for something with these Greeks. */
const greeks = (delta, gamma, vega, theta) => [
  ["Delta", precise(delta), `${change(delta)} if the share price rises by 1`],
  ["Gamma", precise(gamma), "Change in delta if the share price rises by 1"],
  ["Vega", precise(vega / 100), `${change(vega / 100)} if volatility rises by 1 point`],
  ["Theta", precise(theta / 365), `${change(theta / 365)} with each day that passes`],
];

/** Whole months or years in words, and any other time in days. */
function duration(years) {
  const months = Math.round(12 * years);
  if (months >= 1 && Math.abs(12 * years - months) < 1e-6) {
    return months % 12 ? plural(months, "month") : plural(months / 12, "year");
  }
  return plural(Math.max(1, Math.round(365 * years)), "day");
}

/** The text of a box. */
function typed(box) {
  const text = state[box] ?? samples[box];
  if (!text.trim()) throw new PricingError("the box is empty");
  return text;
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
    ...greeks(delta, gamma, vega, theta),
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

/**
 * What a position gains or loses at each share price: evenly spaced rows, and with
 * them the corners of the picture, which lie at the strikes and the break-evens.
 */
function profitCurve(at, [min, max], corners) {
  const even = rows(at(min, max, 241), 3);
  const inside = corners.filter((s) => s > min && s < max).map((s) => at(s, s, 1));
  return { even, points: [...even, ...inside].sort((a, b) => a[0] - b[0]) };
}

/** Says where a position makes money. */
function moneyZone(what, { points }, evens, best) {
  const at = (s) => points.findLast((row) => row[0] <= s)?.[1] ?? points[0][1];
  const [low, high] = evens.map(place);
  if (evens.length === 2) {
    return at((evens[0] + evens[1]) / 2) > 0
      ? `${what} makes money between ${low} and ${high}`
      : `${what} makes money below ${low} or above ${high}`;
  }
  if (evens.length === 1) {
    return `${what} makes money ${points.at(-1)[1] > 0 ? "above" : "below"} ${low}`;
  }
  return `${what} ${best > 0 ? "cannot lose" : "cannot make money"} at these prices`;
}

/** Draws a position on the last day, and if the share price moved there today. */
function drawProfit(figure, { even, points }, evens, spot) {
  const [min, max] = [points[0][0], points.at(-1)[0]];
  const at = (s) => points.findLast((row) => row[0] <= s)?.[1] ?? points[0][1];
  const results = points.flatMap(([, end, today]) => [end, today]);
  const [bottom, top] = [Math.min(0, ...results), Math.max(0, ...results)];
  const room = 0.07 * (top - bottom);
  draw($(figure), {
    x: { min, max, label: "Share price", format: decimals },
    y: { min: bottom - room, max: top + room, format: decimals },
    legend: [
      { name: "On the last day", color: "var(--ink)" },
      { name: "If the price moved there today", color: "var(--gain)" },
    ],
    areas: [
      {
        points: points.map(([s, end]) => [s, 0, Math.max(0, end)]),
        color: "var(--gain-wash)",
      },
      {
        points: points.map(([s, end]) => [s, Math.min(0, end), 0]),
        color: "var(--loss-wash)",
      },
    ],
    rules: [{ x: spot, label: "share price now" }],
    lines: [
      { points: points.map(([s, , today]) => [s, today]), color: "var(--gain)" },
      { points: points.map(([s, end]) => [s, end]), color: "var(--ink)" },
    ],
    dots: evens
      .filter((s) => s > min && s < max)
      .map((s) => ({
        x: s,
        y: 0,
        color: "var(--ink)",
        label: place(s),
        side: at(s * 1.01) > at(s * 0.99) ? "left" : "right",
      })),
    rows: even,
    columns: [
      { name: "Share price", format: place },
      { name: "on the last day", format: money, color: "var(--ink)" },
      { name: "today", format: money, color: "var(--gain)" },
    ],
  });
}

const limit = (amount) => (Number.isFinite(amount) ? money(amount) : "No limit");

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
  const curve = profitCurve(
    (...ends) => pricer.strategy_curve(...position, ...market, ...ends),
    [min, max],
    [...levels, ...evens],
  );
  headline(
    moneyZone(`This ${name.toLowerCase()}`, curve, evens, best),
    `${text} ${cost >= 0 ? `It costs ${money(cost)}` : `You receive ${money(-cost)}`} today.`,
  );
  drawProfit("chart-strategy", curve, evens, spot);

  figures("figures-strategy", [
    cost >= 0
      ? ["Cost", money(cost), "Paid today to open the position"]
      : ["Received", money(-cost), "Paid to you today for taking the risk"],
    ["Largest profit", limit(best), "On the last day"],
    ["Largest loss", limit(worst), "On the last day"],
    ["Chance of profit", percent(chance, 0), "If the assumptions below hold"],
    ...greeks(delta, gamma, vega, theta),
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
    ...greeks(delta, gamma, vega, theta).slice(1),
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
      ...[
        "",
        "Quantity",
        "Price",
        "Volatility",
        "Value",
        "Delta",
        "Gamma",
        "Vega",
        "Theta",
      ].map((name) => element("th", {}, name)),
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

const CHAIN = ["chain", "chainDays", "chainSpot", "chainRate", "chainDividend"];
let chain; // what the library's current quotes say
const STRIKES = ["q0", "q1", "q2", "q3"]; // of the position at the quoted prices
let offered; // the strikes in their menus

/**
 * The quotes in the box, and the market they point to where nobody typed it. They
 * are read again only when one of these inputs has changed.
 */
function openChain() {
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

  const [found, unknown] = attempt(() => pricer.chain_spot()[0]);
  const [parity, reason] = attempt(() => {
    if ((spot ?? found) == null) throw new PricingError(unknown);
    return rows(pricer.chain_parity(spot ?? found), 6);
  });
  Object.assign(chain, { found, spot: spot ?? found });
  Object.assign(chain, { rate: rate ?? 0, dividend: dividend ?? 0 });
  if (parity) {
    const [[, , , ...all], ...expiries] = parity;
    // The forward prices fix the difference between the two rates, so with one of
    // them the other follows.
    const difference = 100 * (all[0] - all[1]);
    chain.rate = rate ?? (dividend == null ? 100 * all[0] : dividend + difference);
    chain.dividend = dividend ?? chain.rate - difference;
    const odd = rows(pricer.chain_suspects(chain.spot), 3);
    chain.parity = { rate: all[0], dividend: all[1], error: all[2], expiries, odd };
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
function fitChain() {
  const { quotes, spot, expiries } = openChain();
  if (chain.fit || spot == null || spotGap() > 0.5) return chain.fit;
  // Where nobody typed a rate, the library reads it from the quotes. Every expiry
  // keeps its own forward price then.
  const known = (key) => (state[key] == null ? NaN : state[key] / 100);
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
function endYears() {
  const { curved } = fitChain();
  return curved[Math.min(state.endExpiry, curved.length - 1)];
}

/** The final share prices with a tenth of the chances below and above, rounded. */
function likelyRange() {
  const [fit] = attempt(fitChain);
  if (!fit || fit.problem) return [null, null];
  const years = endYears();
  const [low, high] = [0.1, 0.9].map((c) => pricer.surface_quantile(c, years)[0]);
  const step = 10 ** Math.floor(Math.log10((high - low) / 20));
  return [low, high].map((v) => Number((Math.round(v / step) * step).toPrecision(12)));
}

/** Whether nothing in the quotes tells how much of the forward price is dividends. */
const guessesDividend = () =>
  openChain().expiries.length === 1 && state.chainSpot == null && state.chainRate == null;

/** How far the typed share price is from the one behind the quotes, as a fraction. */
function spotGap() {
  const { spot, found } = openChain();
  return spot && found ? Math.max(spot / found, found / spot) - 1 : 0;
}
const foundSpot = () => level(Number(openChain().found.toPrecision(4)));

/** Where the share price or a rate comes from, unless someone typed it. */
function origin(key) {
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

/** Tells the table without an expiry from the others, if there are any. */
const among = () => (openChain().expiries?.length > 1 ? "on top " : "");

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

function showQuotes() {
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

/**
 * The strikes that a position at the quoted prices can have, and the ones it has.
 * Null if there are too few quotes for it.
 */
function quotedStrikes() {
  const { quotes, strikes, spot } = openChain();
  const { needs, among } = POSITIONS[state.quoted];
  const years = endYears();
  const listed = quotes.filter((q) => q.years === years);
  const byName = new Map(listed.map((q) => [`${q.put} ${q.strike}`, q]));
  const options = (i, strike) => needs[i].map((put) => byName.get(`${put} ${strike}`));

  // The strikes must rise, so each leaves room for the others.
  const all = needs.map((_, i) => strikes.filter((k) => options(i, k).every(Boolean)));
  let end = -Infinity;
  const least = all.map((list) => (end = list.find((k) => k > end) ?? Infinity));
  end = Infinity;
  const most = all.toReversed().map((list) => (end = list.findLast((k) => k < end) ?? 0));
  const choices = all.map((list, i) =>
    list.filter((k) => k >= least[i] && k <= most.at(-1 - i)),
  );
  if (choices.some((list) => !list.length)) return null;

  // Without a choice, take strikes near the usual ones that trade close to their
  // worth. In the money, the gap between bid and ask can be wide.
  const wrong = (i, strike) => options(i, strike).some((q) => q.wrong);
  const sound = (i, strike) => options(i, strike).every((q) => q.used || q.spare);
  const dear = (i, strike) =>
    options(i, strike).reduce((sum, q) => sum + Math.abs(q.price - q.worth) + q.error, 0);
  const best = (list, off) => list.reduce((a, b) => (off(b) < off(a) ? b : a));
  const [low, high] = likelyRange();
  const usual = among(low, spot, high);
  const wanted = STRIKES.map((key) => state[key]);
  const chosen = [];
  choices.forEach((list, i) => {
    const free = list.filter((k) => k > (chosen[i - 1] ?? 0));
    const good = free.filter((k) => sound(i, k));
    chosen.push(
      wanted[i] == null
        ? best(good.length ? good : free, (k) => Math.abs(k - usual[i]) + 10 * dear(i, k))
        : best(free, (k) => Math.abs(k - wanted[i])),
    );
  });

  // The outer strikes of a butterfly or a condor should lie equally far out.
  const last = chosen.length - 1;
  if (last > 1 && wanted[0] == null && wanted[last] == null) {
    const [down, up] = [chosen[1], chosen[last - 1]];
    const below = choices[0].filter((k) => k < down && sound(0, k));
    const above = choices[last].filter((k) => k > up && sound(last, k));
    const pairs = below.flatMap((a) => above.map((b) => [a, b]));
    const width = usual[1] - usual[0];
    const off = ([a, b]) =>
      10 * (Math.abs(b - up - (down - a)) + dear(0, a) + dear(last, b)) +
      Math.abs((b - up + down - a) / 2 - width);
    if (pairs.length) [chosen[0], chosen[last]] = best(pairs, off);
  }
  return { choices, chosen, wrong };
}

/** Chooses one strike of the position. The others only move if they are in its way. */
function chooseStrike(place, strike) {
  const { choices, chosen } = offered;
  chosen[place] = strike;
  for (let i = place - 1; i >= 0; i--) {
    const next = chosen[i + 1];
    if (chosen[i] >= next) chosen[i] = choices[i].findLast((k) => k < next);
  }
  for (let i = place + 1; i < chosen.length; i++) {
    const before = chosen[i - 1];
    if (chosen[i] <= before) chosen[i] = choices[i].find((k) => k > before);
  }
  chosen.forEach((k, i) => (state[STRIKES[i]] = k));
}

/** A position opened at the quoted prices, as the fitted curves judge it. */
function showPosition() {
  const { spot, source } = openChain();
  const { problem, curved } = fitChain();
  $("position-section").hidden = Boolean(problem);
  if (problem) return;

  const { name, strikes, text } = POSITIONS[state.quoted];
  const years = endYears();
  const found = (offered = quotedStrikes());
  const dates = Object.entries(curved.map(duration));
  showMenu("quoted-expiry", dates.length > 1 && "Expiry", dates, curved.indexOf(years));
  STRIKES.forEach((id, i) => {
    const mark = (k) => (found.wrong(i, k) ? `${level(k)}, looks wrong` : level(k));
    const options = found?.choices[i]?.map((k) => [k, mark(k)]);
    showMenu(id, options && strikes[i], options, found?.chosen[i]);
  });
  for (const id of ["chart-position", "figures-position", "position-details"]) {
    $(id).hidden = !found;
  }
  if (!found) {
    $("position-text").textContent =
      `There are too few prices here for this position. ${text}`;
    return;
  }

  const levels = found.chosen;
  const position = [state.quoted, ...levels, ...Array(4 - levels.length).fill(0), years];
  const [cost, worth, best, worst, sure, delta, gamma, vega, theta, count, ...rest] =
    pricer.quoted_position(...position);
  const legs = rows(rest.slice(0, 5 * count), 5);
  const evens = rest.slice(5 * count);
  const [least, most] = [0.003, 0.997].map((c) => pricer.surface_quantile(c, years)[0]);
  const [first, last] = [
    Math.min(least, spot, levels[0]),
    Math.max(most, spot, levels.at(-1)),
  ];
  const room = 0.04 * (last - first);
  const ends = [Math.max(0.5 * first, first - room), last + room];
  const curve = profitCurve(
    (...ends) => pricer.quoted_position_curve(...position, ...ends),
    ends,
    [...levels, ...evens],
  );
  const zone = moneyZone(`This ${name.toLowerCase()}`, curve, evens, best);
  const doubtful = levels.filter((strike, i) => found.wrong(i, strike)).length;
  const doubt =
    doubtful > 1
      ? "Some of its prices look old or wrong, so you may not get them."
      : "One of its prices looks old or wrong, so you may not get it.";
  $("position-text").textContent =
    `${zone}${evens.length ? `, and the chance of that is ${chance(sure)}` : ""}.` +
    (doubtful ? ` ${doubt}` : "");
  drawProfit("chart-position", curve, evens, spot);

  const trades = [
    "At the listed prices",
    "Buying at the ask and selling at the bid",
    "At the prices of the last trades",
  ][source];
  // What comes in counts like what is paid, only the other way round.
  const [side, kind, verb] = cost < 0 ? [-1, "Received", "get"] : [1, "Cost", "pay"];
  const [paid, value] = [cost, worth].map((amount) => money(side * amount));
  const gap = money(Math.abs(cost - worth));
  const less = cost < worth === cost >= 0;
  figures("figures-position", [
    [kind, paid, trades],
    ["Largest profit", limit(best), "On the last day"],
    ["Largest loss", limit(worst), "On the last day"],
    [
      "By the curves",
      value,
      paid === value
        ? `The same as you ${verb}`
        : `You ${verb} ${gap} ${less ? "less" : "more"}`,
    ],
    ...greeks(delta, gamma, vega, theta),
  ]);
  showLegs(legs);
}

/** What each part of the position costs, and how much worse than the curves that is. */
function showLegs(legs) {
  const heads = ["", "Price", "Extra cost"];
  const table = legs.map(([quantity, put, strike, price, worth]) => {
    const two = Math.abs(quantity) === 2;
    const option = `${level(strike)} ${put ? "put" : "call"}`;
    const what = two ? `two ${option}s` : `the ${put < 0 ? "share" : option}`;
    return element(
      "tr",
      {},
      element("th", { scope: "row" }, `${quantity > 0 ? "Buy" : "Sell"} ${what}`),
      element("td", {}, `${two ? "2 \u00d7 " : ""}${money(price)}`),
      element("td", {}, money(quantity * (price - worth))),
    );
  });
  const top = heads.map((name) => element("th", { scope: "col" }, name));
  $("legs").replaceChildren(element("tr", {}, ...top), ...table);
}

/** The volatility behind each price, and the curve for each expiry. */
function showCurves(good, twins) {
  const { quotes, strikes, expiries } = openChain();
  const { problem, thin } = fitChain();
  const used = quotes.filter((q) => q.used);
  const notes = [];
  if (!problem) {
    const off = used
      .filter((q) => !thin.includes(q.years))
      .map((q) => 100 * Math.abs(q.vol - q.fitted))
      .sort((a, b) => a - b);
    const reach = decimals(off[Math.ceil(0.9 * off.length) - 1], 2);
    const name = expiries.length > 1 ? "The curves come" : "The curve comes";
    notes.push(`${name} within ${reach} points of volatility of 9 prices in 10.`);
  }
  if (twins) notes.push("Where a call and a put agree, the dot sits inside the ring.");
  $("curves-text").textContent = notes.join(" ");

  // Each picture spans the strikes that count for its expiry, which lie closer
  // together the sooner it is. All have the same height. A wrong price stretches
  // them a little, or else it is only named in the list below.
  const span = (values, others, slack) => {
    const [low, high] = [Math.min(...values), Math.max(...values)];
    const reach = 0.5 * (high - low) + slack;
    const near = others.filter((v) => v > low - reach && v < high + reach);
    return [Math.min(low, ...near), Math.max(high, ...near)];
  };
  const wrong = good.filter((q) => q.wrong);
  const pictures = expiries.map((years) => {
    const strikesIn = (list) =>
      list.filter((q) => q.years === years).map((q) => q.strike);
    const main = [used, good, quotes].map(strikesIn).find((list) => list.length);
    // The few strikes of a thin expiry need more room around them.
    const around = !problem && thin.includes(years) ? [0.1, 0.9] : [];
    const room = around.map((chance) => pricer.surface_quantile(chance, years)[0]);
    const [first, last] = span([...main, ...room], strikesIn(wrong), 0);
    const across = last - first || 0.1 * first;
    const [min, max] = [first - 0.04 * across, last + 0.04 * across];
    const curve = problem ? [] : rows(pricer.surface_curve(years, min, max, 61), 3);
    return { years, min, max, curve };
  });
  const [least, most] = span(
    [
      ...(used.length ? used : good).map((q) => q.vol),
      ...pictures.flatMap(({ curve }) => curve.map(([, vol]) => vol)),
    ],
    wrong.map((q) => q.vol),
    0.02,
  );
  const room = 0.08 * (most - least) + 0.002;
  const place = $("chart-quotes");
  while (place.children.length > expiries.length) place.lastChild.remove();
  while (place.children.length < expiries.length) {
    place.append(element("figure", {}, element("figcaption")));
  }
  const shown = pictures.flatMap(({ years, min, max, curve }, i) => {
    const figure = place.children[i];
    figure.querySelector("figcaption").textContent = duration(years);
    const here = good.filter((q) => q.years === years);
    const at = (strike) => here.filter((q) => q.strike === strike);
    const inside = here.filter(
      ({ strike, vol }) =>
        strike >= min && strike <= max && vol >= least - room && vol <= most + room,
    );
    draw(figure, {
      x: { min, max, label: "Strike", format: decimals },
      y: { min: Math.max(0, least - room), max: most + room, format: percentAxis },
      lines: [{ points: curve, color: "var(--gain)" }],
      // The faint ones first, so that the others end up on top.
      dots: inside
        .toSorted((a, b) => b.spare - a.spare || a.put - b.put)
        .map(({ strike, vol, put, spare, wrong }) => ({
          x: strike,
          y: vol,
          color: wrong ? "var(--loss)" : spare ? "var(--faint)" : "var(--ink)",
          ring: put,
        })),
      rows: strikes
        .filter((strike) => at(strike).length)
        .map((strike) => [
          strike,
          at(strike).find((q) => !q.put)?.vol,
          at(strike).find((q) => q.put)?.vol,
          at(strike)[0].fitted,
        ]),
      columns: [
        { name: "Strike", format: level },
        { name: "call", format: (v) => percent(v, 2), mark: false },
        { name: "put", format: (v) => percent(v, 2), mark: false },
        { name: "fitted", format: (v) => percent(v, 2), color: "var(--gain)" },
      ],
      everyRow: true,
    });
    return inside;
  });
  $("spare-key").hidden = !shown.some((q) => q.spare);
  $("wrong-key").hidden = !shown.some((q) => q.wrong);
}

/**
 * Prices that look wrong, curves that offer free money, and expiries that are too
 * thin for a curve.
 */
function showChecks() {
  const { quotes, parity, expiries } = openChain();
  const { problem, thin, gaps } = fitChain();
  const when = (years) => (expiries.length > 1 ? ` in ${duration(years)}` : "");
  const wrong = quotes.filter((q) => q.wrong).toSorted((a, b) => a.years - b.years);
  const checks = wrong.slice(0, 4).map(({ put, strike, years, price, vol, fitted }) => {
    const name = `the ${level(strike)} ${put ? "put" : "call"}${when(years)}`;
    if (!Number.isFinite(vol)) {
      return `No volatility explains ${money(price)} for ${name}, so it is left out.`;
    }
    const curve = Number.isFinite(fitted)
      ? `, and the curve says ${percent(fitted)}`
      : "";
    return `The price of ${name} looks old or wrong, so it is left out: ${money(price)} means ${percent(vol)} volatility${curve}.`;
  });
  if (wrong.length > 4)
    checks.push(`The same goes for ${plural(wrong.length - 4, "other quote")}.`);
  if (!wrong.length) checks.push("No price looks old or wrong.");
  // Where neither of the two is known to be wrong.
  const odd = (parity?.odd ?? []).filter(
    ([strike, years]) => !wrong.some((q) => q.strike === strike && q.years === years),
  );
  for (const [strike, years, gap] of odd.slice(0, 4)) {
    checks.push(
      `The call or the put at ${level(strike)}${when(years)} looks wrong. Together they are ${money(Math.abs(gap))} out of line with the other strikes.`,
    );
  }
  if (odd.length > 4)
    checks.push(`The same goes for ${plural(odd.length - 4, "other pair")}.`);
  for (const [strike, near, far] of gaps) {
    checks.push(
      far
        ? `Near ${level(strike)}, options for ${duration(far)} are too cheap beside those for ${duration(near)}: buying one and selling the other would be free money.`
        : `The curve for ${duration(near)} bends too sharply near ${level(strike)}: a butterfly there would cost less than nothing.`,
    );
  }
  if (!problem && !gaps.length) {
    checks.push(
      expiries.length > 1
        ? "The curves offer no free money: no butterfly or calendar spread has a price below zero."
        : "The curve offers no free money: no butterfly has a price below zero.",
    );
  }
  if (!problem && thin.length) {
    checks.push(
      `Too few strikes for a curve of its own: ${thin.map(duration).join(", ")}. The line there follows from the other expiries.`,
    );
  }
  $("quote-checks").replaceChildren(...checks.map((text) => element("li", {}, text)));
}

/** The price of an option that is not among the quotes. */
function showGap() {
  if (fitChain().problem) {
    $("gap-text").textContent = "This needs fitted curves.";
    return;
  }
  const { strikes, expiries } = openChain();
  const [strike, years] = [read("gapStrike"), read("gapDays") / 365];
  const [prices, refused] = attempt(() => {
    const [, vol] = pricer.surface_curve(years, strike, strike, 1);
    return [vol, ...[0, 1].map((put) => pricer.surface_price(put, strike, years)[0])];
  });
  if (refused) {
    $("gap-text").textContent = sentence(refused);
    return;
  }
  const [vol, call, put] = prices;
  const known =
    strike >= strikes[0] &&
    strike <= strikes.at(-1) &&
    years > expiries[0] - 1e-9 &&
    years < expiries.at(-1) + 1e-9;
  $("gap-text").textContent =
    `At ${percent(vol)} volatility, the call is worth ${money(call)} and the put ${money(put)}.` +
    (known ? "" : " This lies outside the quotes, so treat it as a guess.");
}

/** The rates and forward prices that the calls and puts agree on. */
function showRates(entered) {
  const { parity, reason } = openChain();
  const [text, table] = [$("rates-text"), $("rates")];
  const typed = CHAIN.slice(2).some((key) => state[key] != null);
  $("use-rates").hidden = !typed || !parity;
  table.hidden = $("rates-note").hidden = !parity;
  if (!parity) {
    text.textContent = `These quotes cannot tell. ${sentence(reason)}`;
    return;
  }
  const [rate, dividend] = [parity.rate, parity.dividend].map((v) => percent(v, 2));
  const guess = guessesDividend();
  let choice = "";
  if (state.chainRate != null && state.chainDividend != null) {
    const prices = parity.expiries.length > 1 ? "prices" : "price";
    choice = ` This page uses the ${entered[0]} and ${entered[1]} that you entered, instead of the forward ${prices} below.`;
  } else if (String(entered) !== String([rate, dividend])) {
    choice = ` With what you entered, this page uses ${entered[0]} and ${entered[1]}.`;
  }
  text.textContent =
    `These quotes fit best with an interest rate of ${rate}` +
    (guess ? "" : ` and a dividend yield of ${dividend}`) +
    (Number.isFinite(parity.error)
      ? `, give or take ${decimals(100 * parity.error, 2)} points.`
      : ".") +
    (guess
      ? " Dividends would show with the share price or a second expiry. Until then they count as 0."
      : "") +
    choice;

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
    ...parity.expiries.map(([years, pairs, forward, rate, dividend, error]) =>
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
    localStorage.setItem("options-lab-2", JSON.stringify(state));
  } catch {
    // Without storage the inputs are simply not remembered.
  }
  $("main").classList.remove("broken");
  $("position-section").inert = false;
  try {
    await SHOW[view](run);
  } catch (error) {
    $("main").classList.add("broken");
    $("position-section").inert = true; // its menus belong to other quotes
    const titles = {
      quotes: "Those quotes can’t be read",
      portfolio: "That book can’t be read",
    };
    headline(
      error.title ?? titles[view] ?? "That can’t be priced",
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
    saved = JSON.parse(localStorage.getItem("options-lab-2")) ?? {};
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
  for (const name of ["put", "american", "position", "cell", "quoted"]) {
    if (!$(`${name}-${state[name]}`)) state[name] = DEFAULTS[name];
  }
}

// ---------------------------------------------------------------- Opening quotes

let saved; // when the first table in the box was saved, if it came from a file

/** Puts other quotes in the box. They come with a market of their own. */
function changeQuotes(text) {
  const others = ["gapStrike", "gapDays", "endLow", "endHigh", ...STRIKES];
  for (const key of [...CHAIN, ...others]) state[key] = null;
  Object.assign(state, { chain: text, endExpiry: 0 });
  setExpiry("");
  // An input that is being typed in would keep its old value.
  if (document.activeElement.id in FIELDS) document.activeElement.blur();
}

/**
 * Days from the last trading until options expire at 3:30 pm on a date such as
 * 2027-01-28. That is when the exchanges in India close. They open at 9:15 am and
 * rest at weekends. Once that day is over, the days are below zero.
 */
function daysUntil(date, now) {
  const [year, month, day] = date.split("-").map(Number);
  const at = (days, ...time) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, ...time);
  let last = now < at(0, 9, 15) ? at(-1, 15, 30) : new Date(Math.min(now, at(0, 15, 30)));
  while (last.getDay() % 6 === 0) {
    last = new Date(last.getFullYear(), last.getMonth(), last.getDate() - 1, 15, 30);
  }
  return Math.round((new Date(year, month - 1, day, 15, 30) - last) / 864e4) / 10;
}
const plausible = (days) => days >= FIELDS.chainDays.low && days <= FIELDS.chainDays.high;

/** Sets the days left from a date, as they were at the time of the table. */
function setExpiry(date, time) {
  saved = time;
  const days = date ? daysUntil(date, time ?? new Date()) : null;
  state.chainDays = plausible(days) ? days : null;
  if ($("chain-expiry").value !== date) $("chain-expiry").value = date;
  $("chain-expiry-note").textContent =
    date && days < FIELDS.chainDays.low ? "That day is over." : "";
}

/**
 * Whether a text does not say when the options of its first table expire. Fails if
 * it cannot be read.
 */
function lacksExpiry(text, days = 0) {
  chain = null; // The library keeps the quotes of one text only.
  pricer.write_text(text);
  return pricer.open_chain(days / 365)[0] === 1;
}

/** The table or tables in the box, if they are complete and not a sample. */
function complete() {
  const { quotes, undated, waiting } = openChain();
  const sample = [samples.chain, exchangeTables].includes(state.chain ?? samples.chain);
  if (!quotes.length || waiting || sample) return null;
  const date = $("chain-expiry").value;
  return { text: typed("chain"), undated, date, days: state.chainDays };
}

/**
 * Puts tables in the box, below each other. The fields under the box say when the
 * options of the first expire, and each of the others gets a line that says it.
 */
function showTables([first, ...others], sameMarket) {
  const texts = others.map(({ text, undated, date, days }) => {
    if (!undated) return text;
    const words = { day: "numeric", month: "long", year: "numeric" };
    const when = date && new Date(`${date}T12:00`).toLocaleDateString("en-GB", words);
    return `${when && `# ${when}\n`}Expiry ${days}d\n${text}`;
  });
  const text = [first.text, ...texts].join("\n\n");
  // Each of them can be read, so there is only one thing left to go wrong.
  if (attempt(() => lacksExpiry(text, first.days))[1]) {
    throw new PricingError(
      "two of these tables have the same expiry, so the box stays as it was",
    );
  }
  if (sameMarket) Object.assign(state, { chain: text, endExpiry: 0 });
  else changeQuotes(text);
  setExpiry(first.undated ? first.date : "", first.saved);
  $("chain").value = text;
  $("chain").scrollTop = 0;
}

/** Reads a file with quotes. Nothing leaves the device. */
async function readFile(file) {
  const { name } = file;
  if (file.size > 2e6)
    throw new PricingError(`the file ${name} is too large for a list of options`);
  const bytes = new Uint8Array(await file.arrayBuffer());
  const starts = (...start) => start.every((byte, i) => bytes[i] === byte);
  if (starts(0x50, 0x4b) || starts(0xd0, 0xcf)) {
    throw new PricingError(
      `the file ${name} comes from Excel. Save it there as CSV, then open that`,
    );
  }
  // Excel writes its Unicode text files in UTF-16.
  const text = new TextDecoder(starts(0xff, 0xfe) ? "utf-16le" : "utf-8").decode(bytes);
  // Exchanges often put the expiry in the name, such as NIFTY-18-Jul-2024.csv.
  const [, day, month, year] = name.match(/(\d{1,2})-([A-Z][a-z]{2})-(\d{4})/) ?? [];
  const number = "JanFebMarAprMayJunJulAugSepOctNovDec".indexOf(month) / 3 + 1;
  const known = Number.isInteger(number) && number > 0;
  const two = (part) => String(part).padStart(2, "0");
  const date = known ? `${year}-${two(number)}-${two(day)}` : "";
  const time = new Date(file.lastModified);
  const days = known ? daysUntil(date, time) : 0;
  return {
    ...{ name, text: text.trim(), date, saved: time },
    days: plausible(days) ? days : 0,
  };
}

/** Opens files, beside the quotes in the box if `add` is set and that is possible. */
async function openFiles(files, add) {
  const tables = await Promise.all(files.map(readFile));
  const here = add && complete();
  if (tables.length === 1 && !here) {
    // If it cannot be read, it is still shown, along with the reason.
    const [table] = tables;
    changeQuotes(table.text);
    if (openChain().undated) setExpiry(table.date, table.saved);
    return;
  }
  for (const table of tables) {
    const [undated, refused] = attempt(() => lacksExpiry(table.text));
    if (refused) throw new PricingError(`in ${table.name}, ${refused}`);
    table.undated = undated;
  }
  const open = tables.filter(({ undated, days }) => undated && !days);
  if (open.length > 1) {
    const names = open.map(({ name }) => name).join(" and ");
    throw new PricingError(
      `nothing says when the options in ${names} expire. Open one of these files, enter the date, then add the next`,
    );
  }
  // The soonest first. One without a date gets the fields for it, and lists with
  // the expiry of each option can go anywhere.
  const place = ({ undated, days }) => (undated ? days : 1e6);
  tables.sort((a, b) => place(a) - place(b));
  showTables(here ? [...tables, here] : tables, Boolean(here));
}

/** Opens something, or says below the box why it cannot. */
async function tryOpening(open) {
  try {
    await open();
    refresh();
  } catch (error) {
    $("chain-read").textContent = sentence(refusal(error));
    $("chain-read").classList.add("error");
  }
}

/**
 * A whole table pasted beside others adds an expiry. Over everything, or over a
 * sample, it replaces them.
 */
function pasteTable(event) {
  const { selectionStart, selectionEnd, value } = event.target;
  if (selectionStart === 0 && selectionEnd === value.length) {
    changeQuotes("");
    return;
  }
  const text = event.clipboardData.getData("text").trim();
  const [undated, partial] = attempt(() => lacksExpiry(text));
  // Someone may also be putting a table together piece by piece.
  if (partial || openChain().refused) return;
  event.preventDefault();
  tryOpening(() => {
    const table = { text, undated, date: "", days: 0 };
    const here = complete();
    showTables(here ? [table, here] : [table], Boolean(here));
  });
}

// ---------------------------------------------------------------- Starting

async function start() {
  const names = [
    "options_pricer.wasm",
    "sample_chain.csv",
    "sample_table.csv",
    "sample_table_later.csv",
    "sample_book.csv",
  ];
  const files = names.map(async (name) => {
    const response = await fetch(new URL(name, import.meta.url));
    if (!response.ok) throw new Error(`${name}: ${response.status}`);
    return response;
  });
  const [engine, ...texts] = await Promise.all(files);
  pricer = await loadPricer(await engine.arrayBuffer());
  const [list, near, far, book] = await Promise.all(
    texts.map(async (response) => (await response.text()).trim()),
  );
  Object.assign(samples, { chain: list, book });
  exchangeTables = `Expiry 30d\n${near}\n\nExpiry 58d\n${far}`;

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
    "quoted-positions",
    "quoted",
    POSITIONS.map(({ name }, i) => [i, name]),
  );
  addMenus("quoted-fields", [
    ["quoted-expiry", "endExpiry"],
    ...STRIKES.map((key) => [key, key]),
  ]);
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
  addFields("days-fields", ["chainDays"]);
  addFields("quotes-fields", ["chainSpot", "chainRate", "chainDividend"]);
  addFields("ends-fields", ["endLow", "endHigh"]);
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
  onClick("sample-book", () => {
    const inputs = Object.entries(DEFAULTS).filter(([key]) => key.startsWith("book"));
    Object.assign(state, Object.fromEntries(inputs));
  });
  onClick("sample-chain", () => changeQuotes(null));
  onClick("sample-table", () => changeQuotes(exchangeTables));
  onClick("reset", () => Object.assign(state, DEFAULTS));
  onClick("use-rates", () => {
    for (const key of ["chainSpot", "chainRate", "chainDividend"]) state[key] = null;
  });
  onClick("use-implied", () => {
    state.vol = Number($("use-implied").value);
  });
  $("chain").addEventListener("paste", pasteTable);
  $("chain-expiry").addEventListener("input", ({ target }) => {
    if (target.value) setExpiry(target.value, saved);
    refresh();
  });
  for (const [button, input, add] of [
    ["open-chain", "chain-files", false],
    ["add-chain", "more-files", true],
  ]) {
    $(button).addEventListener("click", () => $(input).click());
    $(input).addEventListener("change", ({ target }) => {
      const files = [...target.files];
      target.value = ""; // so that the same file can be opened again
      if (files.length) tryOpening(() => openFiles(files, add));
    });
  }
  // Files can also be dropped anywhere on the page.
  addEventListener("dragover", (event) => {
    const files = event.dataTransfer.types.includes("Files");
    if (view === "quotes" && files) event.preventDefault();
  });
  addEventListener("drop", (event) => {
    const files = [...event.dataTransfer.files];
    if (view !== "quotes" || !files.length) return;
    event.preventDefault();
    tryOpening(() => openFiles(files, true));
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
