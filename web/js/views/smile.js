// The Heston model: volatility by strike, and the chances it implies.

import { draw } from "../chart.js";
import { read } from "../fields.js";
import { $, headline } from "../page.js";
import { pricer, rows } from "../pricer.js";
import { decimals, percent, percentAxis } from "../words.js";

export const PRESETS = {
  "Share index": { v0: 20, theta: 20, kappa: 2, xi: 60, rho: -70 },
  "Currency pair": { v0: 12, theta: 12, kappa: 3, xi: 50, rho: 0 },
  "Calm for now": { v0: 12, theta: 28, kappa: 3, xi: 50, rho: -50 },
  "No smile": { v0: 20, theta: 20, kappa: 2, xi: 1, rho: 0 },
};

const EXPIRIES = [
  { name: "1 month", years: 1 / 12, color: "var(--step-1)" },
  { name: "6 months", years: 0.5, color: "var(--step-2)" },
  { name: "2 years", years: 2, color: "var(--step-3)" },
];

export function showSmile() {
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
