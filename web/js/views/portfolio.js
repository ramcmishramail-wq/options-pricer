// A list of positions: value, bad days, stress test and the causes of a result.

import { read } from "../fields.js";
import { $, element, figures, headline } from "../page.js";
import { pricer, PricingError, rows } from "../pricer.js";
import { state, typed } from "../state.js";
import { change, decimals, duration, greeks, money, percent, plural } from "../words.js";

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

/** The stress test is a table of radio buttons, so arrow keys move through it. */
export function addGrid() {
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

export function showPortfolio() {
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
