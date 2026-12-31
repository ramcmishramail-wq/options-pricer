// A position opened at the quoted prices.

import { endYears, fitChain, likelyRange, openChain } from "../chain.js";
import { $, element, figures, showMenu } from "../page.js";
import { drawProfit, limit, moneyZone, POSITIONS, profitCurve } from "../positions.js";
import { pricer, rows } from "../pricer.js";
import { state } from "../state.js";
import { chance, duration, greeks, level, money } from "../words.js";

export const STRIKES = ["q0", "q1", "q2", "q3"]; // of the position at the quoted prices

let offered; // the strikes in their menus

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
export function chooseStrike(place, strike) {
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
export function showPosition() {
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
