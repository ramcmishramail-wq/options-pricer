// Selling an option and hedging it with shares, many times over.

import { draw } from "../chart.js";
import { contract, read } from "../fields.js";
import { $, element, figures, headline } from "../page.js";
import { pricer } from "../pricer.js";
import { state } from "../state.js";
import { decimals, money, percent, percentAxis, plural } from "../words.js";

// Days between adjustments of the hedge.
export const EVERY = {
  once: { name: "Never", text: "at the start only", gap: Infinity },
  month: { name: "Monthly", text: "monthly", gap: 30 },
  week: { name: "Weekly", text: "weekly", gap: 7 },
  day: { name: "Daily", text: "daily", gap: 1 },
  quarter: { name: "4 times a day", text: "four times a day", gap: 0.25 },
};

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

export async function showHedging(pause) {
  drawHedging(hedge(state.every, 2e5));
  // Once the inputs settle, use more paths and try every frequency.
  if (!(await pause(200))) return;
  const all = [];
  for (const every of Object.keys(EVERY)) {
    all.push({ every, ...hedge(every, 1e6) });
    if (!(await pause())) return;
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
