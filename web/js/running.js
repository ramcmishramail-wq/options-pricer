// Shows the open view again whenever an input changes, and remembers the inputs.

import { complain, FIELDS, showInputs } from "./fields.js";
import { $, headline } from "./page.js";
import { refusal } from "./pricer.js";
import { DEFAULTS, samples, state } from "./state.js";
import { EVERY, showHedging } from "./views/hedging.js";
import { showMethods } from "./views/methods.js";
import { showOption } from "./views/option.js";
import { showPortfolio } from "./views/portfolio.js";
import { chooseStrike, STRIKES } from "./views/quotes-position.js";
import { showQuotes } from "./views/quotes.js";
import { showSmile } from "./views/smile.js";
import { showStrategy } from "./views/strategy.js";
import { sentence } from "./words.js";

const SHOW = {
  option: showOption,
  strategy: showStrategy,
  portfolio: showPortfolio,
  hedging: showHedging,
  smile: showSmile,
  quotes: showQuotes,
  methods: showMethods,
};

export let view = "option";

let waiting;
/** Shows the inputs and the view again, once for all changes of a moment. */
export function refresh() {
  $("main").setAttribute("aria-busy", "true");
  waiting ??= requestAnimationFrame(() => {
    waiting = null;
    update();
  });
}

/** Runs an action when a button is pressed. */
export function onClick(id, action) {
  $(id).addEventListener("click", () => {
    action();
    refresh();
  });
}

let runs = 0;
async function update() {
  const run = ++runs;
  /** Lets the page respond during slow work. False once the inputs have moved on. */
  const pause = async (milliseconds = 0) => {
    await new Promise((next) => setTimeout(next, milliseconds));
    return run === runs;
  };
  $("main").setAttribute("aria-busy", "true");
  showInputs();
  remember();
  $("main").classList.remove("broken");
  $("position-section").inert = false;
  try {
    await SHOW[view](pause);
  } catch (error) {
    $("main").classList.add("broken");
    $("position-section").inert = true; // its menus belong to other quotes
    const titles = {
      quotes: "Those quotes can’t be read",
      portfolio: "That book can’t be read",
    };
    headline(
      error.title ?? titles[view] ?? "That can’t be priced",
      sentence(error.message),
    );
    refusal(error);
  } finally {
    if (run === runs) $("main").removeAttribute("aria-busy");
  }
}

/** Opens the view that the address names. */
export function openView() {
  const name = location.hash.slice(1);
  view = name in SHOW ? name : "option";
  for (const part of document.querySelectorAll("[data-view]")) {
    part.hidden = !part.dataset.view.split(" ").includes(view);
  }
  for (const link of $("nav").children) {
    const here = link.hash === `#${view}`;
    if (here) {
      link.setAttribute("aria-current", "page");
      const { offsetLeft, offsetWidth } = link;
      $("nav").scrollLeft = offsetLeft - ($("nav").clientWidth - offsetWidth) / 2;
    } else {
      link.removeAttribute("aria-current");
    }
  }
  $("strike")
    .closest(".field")
    .classList.toggle("unused", view === "strategy");
  update();
}

const STORAGE = "options-lab-2";

function remember() {
  try {
    localStorage.setItem(STORAGE, JSON.stringify(state));
  } catch {
    // Without storage the inputs are simply not remembered.
  }
}

/** Brings back the inputs of the last visit, as far as they are still valid. */
export function restore() {
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem(STORAGE)) ?? {};
  } catch {
    // Nothing usable was stored.
  }
  for (const [key, value] of Object.entries(saved)) {
    const { low = -Infinity, high = Infinity } = FIELDS[key] ?? {};
    const fits = typeof value === "number" && value >= low && value <= high;
    if (!(key in DEFAULTS)) continue;
    if (value === null ? DEFAULTS[key] === null : fits) state[key] = value;
  }
  if (saved.every in EVERY) state.every = saved.every;
  for (const box of Object.keys(samples)) {
    if (typeof saved[box] === "string") state[box] = saved[box];
  }
  for (const name of ["put", "american", "position", "cell", "quoted"]) {
    if (!$(`${name}-${state[name]}`)) state[name] = DEFAULTS[name];
  }
}

export function onInput({ target }) {
  const key = target.id.replace("-slide", "");
  const field = FIELDS[key];
  if (field) {
    const value = target.valueAsNumber;
    const empty = field.optional && target.value === "";
    if (!empty && !(value >= field.low && value <= field.high)) {
      const [low, high] = [field.low, field.high].map((v) => v.toLocaleString());
      complain(key, `Enter a number from ${low} to ${high}.`);
      return;
    }
    state[key] = empty ? null : value;
    complain(key, "");
    if (key === "chainDays")
      $("chain-expiry").value = $("chain-expiry-note").textContent = "";
    if (key === "spot" && target.type === "number" && value !== state.base) {
      state.base = value;
      state.market = null;
    }
  } else if (key in samples) {
    state[key] = target.value;
  } else if (target.name in state) {
    const { value } = target;
    const strike = STRIKES.indexOf(target.name);
    if (strike >= 0) chooseStrike(strike, Number(value));
    else state[target.name] = target.name === "every" ? value : Number(value);
    if (target.name === "position") centre();
    if (target.name === "quoted") for (const key of STRIKES) state[key] = null;
  } else {
    return;
  }
  refresh();
}

/** Puts the strikes of the strategy back around the share price. */
export function centre() {
  for (const key of ["k0", "k1", "k2", "k3"]) state[key] = null;
}
