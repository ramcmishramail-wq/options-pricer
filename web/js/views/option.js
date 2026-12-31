// One option: its value, when to exercise it, and the volatility behind a price.

import { draw } from "../chart.js";
import { contract, read } from "../fields.js";
import { $, figures, headline } from "../page.js";
import { pricer, refusal, rows } from "../pricer.js";
import { state } from "../state.js";
import {
  change,
  decimals,
  greeks,
  money,
  percent,
  plural,
  precise,
  sentence,
} from "../words.js";

export function showOption() {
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
