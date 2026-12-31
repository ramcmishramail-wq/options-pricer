// A position of several options, priced with one volatility.

import { contract, read } from "../fields.js";
import { figures, headline } from "../page.js";
import { drawProfit, limit, moneyZone, POSITIONS, profitCurve } from "../positions.js";
import { pricer } from "../pricer.js";
import { state } from "../state.js";
import { greeks, money, percent } from "../words.js";

export function showStrategy() {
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
