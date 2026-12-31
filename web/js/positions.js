// The strategies, and how to show what a position gains or loses.

import { draw } from "./chart.js";
import { $ } from "./page.js";
import { rows } from "./pricer.js";
import { decimals, money, place } from "./words.js";

// `at` has the usual strikes as multiples of the share price. With quotes, `among`
// picks them from the share price and the two ends of the likely range, and `needs`
// says which options each strike must have: 0 is a call and 1 a put.
export const POSITIONS = [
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

/**
 * What a position gains or loses at each share price: evenly spaced rows, and with
 * them the corners of the picture, which lie at the strikes and the break-evens.
 */
export function profitCurve(at, [min, max], corners) {
  const even = rows(at(min, max, 241), 3);
  const inside = corners.filter((s) => s > min && s < max).map((s) => at(s, s, 1));
  return { even, points: [...even, ...inside].sort((a, b) => a[0] - b[0]) };
}

/** Says where a position makes money. */
export function moneyZone(what, { points }, evens, best) {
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
export function drawProfit(figure, { even, points }, evens, spot) {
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

export const limit = (amount) => (Number.isFinite(amount) ? money(amount) : "No limit");
