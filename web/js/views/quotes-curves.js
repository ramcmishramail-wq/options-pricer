// The curves through the quotes, and what does not fit them.

import { CHAIN, fitChain, guessesDividend, openChain } from "../chain.js";
import { draw } from "../chart.js";
import { read } from "../fields.js";
import { $, element } from "../page.js";
import { attempt, pricer, rows } from "../pricer.js";
import { state } from "../state.js";
import {
  decimals,
  duration,
  level,
  money,
  percent,
  percentAxis,
  plural,
  sentence,
} from "../words.js";

/** The volatility behind each price, and the curve for each expiry. */
export function showCurves(good, twins) {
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
export function showChecks() {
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
export function showGap() {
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
export function showRates(entered) {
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
    (parity.trust < 0.8
      ? " With so little time left they hardly tell the rate, so this leans towards what rates usually are."
      : "") +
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
