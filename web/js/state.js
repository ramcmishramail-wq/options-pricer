// What the person entered, and the samples shown until then.

import { PricingError } from "./pricer.js";

// Percentages are kept as typed (25 for 25%). `null` means the input follows
// another one until someone sets it.
export const DEFAULTS = {
  put: 1,
  american: 1,
  spot: 100,
  base: 100, // the last share price typed: sets the scale of sliders and strikes
  strike: null,
  days: 90,
  vol: 25,
  rate: 5,
  dividend: 0,
  market: 8.5,
  position: 4,
  k0: null,
  k1: null,
  k2: null,
  k3: null,
  real: null,
  cost: 0.1,
  every: "day",
  v0: 20,
  theta: 20,
  kappa: 2,
  xi: 60,
  rho: -70,
  book: null,
  bookSpot: 100,
  bookRate: 4,
  bookDividend: 1,
  bookDays: 7,
  cell: 20,
  chain: null,
  chainDays: null,
  chainSpot: null,
  chainRate: null,
  chainDividend: null,
  gapStrike: null,
  gapDays: null,
  endExpiry: 0,
  endLow: null,
  endHigh: null,
  quoted: 4,
  q0: null,
  q1: null,
  q2: null,
  q3: null,
};

export const state = { ...DEFAULTS };

export const samples = {}; // the text shown in each box until someone types there
export let exchangeTables; // the other sample of quotes, for two expiries

export function setSamples(list, near, far, book) {
  Object.assign(samples, { chain: list, book });
  exchangeTables = `Expiry 30d\n${near}\n\nExpiry 58d\n${far}`;
}

/** The text of a box. */
export function typed(box) {
  const text = state[box] ?? samples[box];
  if (!text.trim()) throw new PricingError("the box is empty");
  return text;
}
