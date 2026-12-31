// Numbers, times and Greeks in words.

export function decimals(value, digits) {
  // Rounding first, and adding 0, avoids a minus sign in front of 0.00.
  const text = (Number(value.toFixed(digits)) + 0).toLocaleString(undefined, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
  return text.replace("-", "\u2212");
}

/** Two decimals, or two significant digits for a small amount. */
export function money(value) {
  const size = Math.abs(value);
  if (size < 5e-7) return decimals(0, 2);
  if (size >= 1e5) return decimals(value, 0);
  return decimals(value, size >= 0.1 ? 2 : Math.min(7, 1 - Math.floor(Math.log10(size))));
}

/** Three significant digits, for the Greeks. */
export function precise(value) {
  const size = Math.abs(value);
  if (size < 5e-7) return "0";
  if (size >= 1) return money(value);
  return decimals(value, Math.min(7, 2 - Math.floor(Math.log10(size))));
}

/** A price without needless decimals: 23,300 or 102.50. */
export const level = (strike) =>
  Number.isInteger(strike) ? decimals(strike, 0) : money(strike);

/** A share price that comes out of a calculation: 25,266 or 112.39. */
export const place = (price) => (price >= 1e4 ? decimals(price, 0) : money(price));

export const percent = (value, digits = 1) => `${decimals(100 * value, digits)}%`;

export const percentAxis = (value, digits) => percent(value, Math.max(0, digits - 2));

/** A chance in whole percents, except when it is almost none or certain. */
export const chance = (v) => {
  if (v < 0.001) return "under 0.1%";
  if (v > 0.999) return "over 99.9%";
  return percent(v, v < 0.01 || v > 0.99 ? 1 : 0);
};

export const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;

export const sentence = (text) => text[0].toUpperCase() + text.slice(1) + ".";

export const change = (value) =>
  `${value >= 0 ? "Gains" : "Loses"} ${money(Math.abs(value))}`;

/** Four key figures for something with these Greeks. */
export const greeks = (delta, gamma, vega, theta) => [
  ["Delta", precise(delta), `${change(delta)} if the share price rises by 1`],
  ["Gamma", precise(gamma), "Change in delta if the share price rises by 1"],
  ["Vega", precise(vega / 100), `${change(vega / 100)} if volatility rises by 1 point`],
  ["Theta", precise(theta / 365), `${change(theta / 365)} with each day that passes`],
];

/** Whole months or years in words, and any other time in days. */
export function duration(years) {
  const months = Math.round(12 * years);
  if (months >= 1 && Math.abs(12 * years - months) < 1e-6) {
    return months % 12 ? plural(months, "month") : plural(months / 12, "year");
  }
  return plural(Math.max(1, Math.round(365 * years)), "day");
}
