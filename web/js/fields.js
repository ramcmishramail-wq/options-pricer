// The number inputs: their limits, sliders and notes, and the values in them.

import { among, likelyRange, openChain, origin } from "./chain.js";
import { $, element } from "./page.js";
import { POSITIONS } from "./positions.js";
import { samples, state } from "./state.js";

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

export const FIELDS = {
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

export const read = (key) => state[key] ?? FIELDS[key].follow?.() ?? null;

/** Labels, notes and the ends of sliders can depend on other inputs. */
const current = (value) => (typeof value === "function" ? value() : value);

export function contract() {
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

export function addFields(place, keys) {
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

/** Shows the state in every input, except the one being typed in. */
export function showInputs() {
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
}

export function complain(key, problem) {
  $(key).setAttribute("aria-invalid", Boolean(problem));
  $(`${key}-note`).textContent = problem || (current(FIELDS[key].help) ?? "");
  $(`${key}-note`).classList.toggle("error", Boolean(problem));
}
