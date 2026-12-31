// The same option priced by every method.

import { draw } from "../chart.js";
import { contract } from "../fields.js";
import { $, element, headline } from "../page.js";
import { pricer, refusal, rows } from "../pricer.js";
import { decimals, money, sentence } from "../words.js";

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

export async function showMethods(pause) {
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
    if (!(await pause())) return;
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
