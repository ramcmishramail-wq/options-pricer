// Starts the page: loads the library and the samples, adds the inputs, and connects
// the buttons.

import { addFields } from "./fields.js";
import { connectOpening } from "./opening.js";
import { $, addChoices, addMenus, element, headline } from "./page.js";
import { POSITIONS } from "./positions.js";
import { loadPricer } from "./pricer.js";
import { centre, onClick, onInput, openView, refresh, restore } from "./running.js";
import { DEFAULTS, setSamples, state } from "./state.js";
import { EVERY } from "./views/hedging.js";
import { addGrid } from "./views/portfolio.js";
import { STRIKES } from "./views/quotes-position.js";
import { PRESETS } from "./views/smile.js";

/** Fetches a file that lies beside the page. */
async function load(name) {
  const response = await fetch(new URL(`../${name}`, import.meta.url));
  if (!response.ok) throw new Error(`${name}: ${response.status}`);
  return response;
}

async function start() {
  const [engine, ...samples] = await Promise.all(
    [
      "options_pricer.wasm",
      "sample_chain.csv",
      "sample_table.csv",
      "sample_table_later.csv",
      "sample_book.csv",
    ].map(load),
  );
  await loadPricer(await engine.arrayBuffer());
  const texts = await Promise.all(samples.map((response) => response.text()));
  setSamples(...texts.map((text) => text.trim()));

  addInputs();
  restore();
  $("main").hidden = false;
  connect();
  openView();
}

function addInputs() {
  addChoices("put", "put", [
    [0, "Call"],
    [1, "Put"],
  ]);
  addChoices("american", "american", [
    [1, "American"],
    [0, "European"],
  ]);
  addChoices(
    "positions",
    "position",
    POSITIONS.map(({ name }, i) => [i, name]),
  );
  addChoices(
    "quoted-positions",
    "quoted",
    POSITIONS.map(({ name }, i) => [i, name]),
  );
  addMenus("quoted-fields", [
    ["quoted-expiry", "endExpiry"],
    ...STRIKES.map((key) => [key, key]),
  ]);
  addChoices(
    "every",
    "every",
    Object.entries(EVERY).map(([key, { name }]) => [key, name]),
  );
  addFields("contract", ["spot", "strike", "days", "vol", "rate", "dividend"]);
  addFields("market-fields", ["market"]);
  addFields("strikes", ["k0", "k1", "k2", "k3"]);
  addFields("hedging-fields", ["real", "cost"]);
  addFields("smile-fields", ["v0", "theta", "kappa", "xi", "rho"]);
  addFields("book-fields", ["bookSpot", "bookRate", "bookDividend", "bookDays"]);
  addFields("days-fields", ["chainDays"]);
  addFields("quotes-fields", ["chainSpot", "chainRate", "chainDividend"]);
  addFields("ends-fields", ["endLow", "endHigh"]);
  addFields("gap-fields", ["gapStrike", "gapDays"]);
  addGrid();
  for (const [i, name] of Object.keys(PRESETS).entries()) {
    $("presets").append(element("button", { type: "button", id: `preset-${i}` }, name));
  }
}

function connect() {
  $("main").addEventListener("input", onInput);
  $("main").addEventListener("focusout", refresh);
  $("inputs").addEventListener("submit", (event) => event.preventDefault());
  onClick("centre", centre);
  onClick("reset", () => Object.assign(state, DEFAULTS));
  onClick("sample-book", () => {
    const inputs = Object.entries(DEFAULTS).filter(([key]) => key.startsWith("book"));
    Object.assign(state, Object.fromEntries(inputs));
  });
  onClick("use-implied", () => {
    state.vol = Number($("use-implied").value);
  });
  for (const [i, values] of Object.values(PRESETS).entries()) {
    onClick(`preset-${i}`, () => Object.assign(state, values));
  }
  connectOpening();
  addEventListener("hashchange", openView);
  // The style sheet keeps the inputs in sight, and needs to know their height.
  const form = $("inputs");
  const height = new ResizeObserver(() =>
    form.style.setProperty("--form-height", `${form.offsetHeight}px`),
  );
  height.observe(form);
}

start().catch((error) => {
  headline(
    "The pricing engine did not load",
    `Reload the page to try again. (${error.message})`,
  );
});
