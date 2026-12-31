// Puts other quotes in the box: from files, the clipboard or a sample.

import { CHAIN, complete, lacksExpiry, openChain } from "./chain.js";
import { FIELDS } from "./fields.js";
import { $ } from "./page.js";
import { attempt, PricingError, refusal } from "./pricer.js";
import { onClick, refresh, view } from "./running.js";
import { exchangeTables, state } from "./state.js";
import { STRIKES } from "./views/quotes-position.js";
import { sentence } from "./words.js";

let saved; // when the first table in the box was saved, if it came from a file

/** Puts other quotes in the box. They come with a market of their own. */
function changeQuotes(text) {
  const others = ["gapStrike", "gapDays", "endLow", "endHigh", ...STRIKES];
  for (const key of [...CHAIN, ...others]) state[key] = null;
  Object.assign(state, { chain: text, endExpiry: 0 });
  setExpiry("");
  // An input that is being typed in would keep its old value.
  if (document.activeElement.id in FIELDS) document.activeElement.blur();
}

/**
 * Days from the last trading until options expire at 3:30 pm on a date such as
 * 2027-01-28. That is when the exchanges in India close. They open at 9:15 am and
 * rest at weekends. Once that day is over, the days are below zero.
 */
function daysUntil(date, now) {
  const [year, month, day] = date.split("-").map(Number);
  const at = (days, ...time) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, ...time);
  let last = now < at(0, 9, 15) ? at(-1, 15, 30) : new Date(Math.min(now, at(0, 15, 30)));
  while (last.getDay() % 6 === 0) {
    last = new Date(last.getFullYear(), last.getMonth(), last.getDate() - 1, 15, 30);
  }
  return Math.round((new Date(year, month - 1, day, 15, 30) - last) / 864e4) / 10;
}

const plausible = (days) => days >= FIELDS.chainDays.low && days <= FIELDS.chainDays.high;

/** Sets the days left from a date, as they were at the time of the table. */
function setExpiry(date, time) {
  saved = time;
  const days = date ? daysUntil(date, time ?? new Date()) : null;
  state.chainDays = plausible(days) ? days : null;
  if ($("chain-expiry").value !== date) $("chain-expiry").value = date;
  $("chain-expiry-note").textContent =
    date && days < FIELDS.chainDays.low ? "That day is over." : "";
}

/**
 * Puts tables in the box, below each other. The fields under the box say when the
 * options of the first expire, and each of the others gets a line that says it.
 */
function showTables([first, ...others], sameMarket) {
  const texts = others.map(({ text, undated, date, days }) => {
    if (!undated) return text;
    const words = { day: "numeric", month: "long", year: "numeric" };
    const when = date && new Date(`${date}T12:00`).toLocaleDateString("en-GB", words);
    return `${when && `# ${when}\n`}Expiry ${days}d\n${text}`;
  });
  const text = [first.text, ...texts].join("\n\n");
  // Each of them can be read, so there is only one thing left to go wrong.
  if (attempt(() => lacksExpiry(text, first.days))[1]) {
    throw new PricingError(
      "two of these tables have the same expiry, so the box stays as it was",
    );
  }
  if (sameMarket) Object.assign(state, { chain: text, endExpiry: 0 });
  else changeQuotes(text);
  setExpiry(first.undated ? first.date : "", first.saved);
  $("chain").value = text;
  $("chain").scrollTop = 0;
}

/** Reads a file with quotes. Nothing leaves the device. */
async function readFile(file) {
  const { name } = file;
  if (file.size > 2e6)
    throw new PricingError(`the file ${name} is too large for a list of options`);
  const bytes = new Uint8Array(await file.arrayBuffer());
  const starts = (...start) => start.every((byte, i) => bytes[i] === byte);
  if (starts(0x50, 0x4b) || starts(0xd0, 0xcf)) {
    throw new PricingError(
      `the file ${name} comes from Excel. Save it there as CSV, then open that`,
    );
  }
  // Excel writes its Unicode text files in UTF-16.
  const text = new TextDecoder(starts(0xff, 0xfe) ? "utf-16le" : "utf-8").decode(bytes);
  // Exchanges often put the expiry in the name, such as NIFTY-18-Jul-2024.csv.
  const [, day, month, year] = name.match(/(\d{1,2})-([A-Z][a-z]{2})-(\d{4})/) ?? [];
  const number = "JanFebMarAprMayJunJulAugSepOctNovDec".indexOf(month) / 3 + 1;
  const known = Number.isInteger(number) && number > 0;
  const two = (part) => String(part).padStart(2, "0");
  const date = known ? `${year}-${two(number)}-${two(day)}` : "";
  const time = new Date(file.lastModified);
  const days = known ? daysUntil(date, time) : 0;
  return {
    ...{ name, text: text.trim(), date, saved: time },
    days: plausible(days) ? days : 0,
  };
}

/** Opens files, beside the quotes in the box if `add` is set and that is possible. */
async function openFiles(files, add) {
  const tables = await Promise.all(files.map(readFile));
  const here = add && complete();
  if (tables.length === 1 && !here) {
    // If it cannot be read, it is still shown, along with the reason.
    const [table] = tables;
    changeQuotes(table.text);
    if (openChain().undated) setExpiry(table.date, table.saved);
    return;
  }
  for (const table of tables) {
    const [undated, refused] = attempt(() => lacksExpiry(table.text));
    if (refused) throw new PricingError(`in ${table.name}, ${refused}`);
    table.undated = undated;
  }
  const open = tables.filter(({ undated, days }) => undated && !days);
  if (open.length > 1) {
    const names = open.map(({ name }) => name).join(" and ");
    throw new PricingError(
      `nothing says when the options in ${names} expire. Open one of these files, enter the date, then add the next`,
    );
  }
  // The soonest first. One without a date gets the fields for it, and lists with
  // the expiry of each option can go anywhere.
  const place = ({ undated, days }) => (undated ? days : 1e6);
  tables.sort((a, b) => place(a) - place(b));
  showTables(here ? [...tables, here] : tables, Boolean(here));
}

/** Opens something, or says below the box why it cannot. */
async function tryOpening(open) {
  try {
    await open();
    refresh();
  } catch (error) {
    $("chain-read").textContent = sentence(refusal(error));
    $("chain-read").classList.add("error");
  }
}

/**
 * A whole table pasted beside others adds an expiry. Over everything, or over a
 * sample, it replaces them.
 */
function pasteTable(event) {
  const { selectionStart, selectionEnd, value } = event.target;
  if (selectionStart === 0 && selectionEnd === value.length) {
    changeQuotes("");
    return;
  }
  const text = event.clipboardData.getData("text").trim();
  const [undated, partial] = attempt(() => lacksExpiry(text));
  // Someone may also be putting a table together piece by piece.
  if (partial || openChain().refused) return;
  event.preventDefault();
  tryOpening(() => {
    const table = { text, undated, date: "", days: 0 };
    const here = complete();
    showTables(here ? [table, here] : [table], Boolean(here));
  });
}

/** Connects everything that can change the quotes, apart from typing. */
export function connectOpening() {
  onClick("sample-chain", () => changeQuotes(null));
  onClick("sample-table", () => changeQuotes(exchangeTables));
  onClick("use-rates", () => {
    for (const key of ["chainSpot", "chainRate", "chainDividend"]) state[key] = null;
  });
  $("chain").addEventListener("paste", pasteTable);
  $("chain-expiry").addEventListener("input", ({ target }) => {
    if (target.value) setExpiry(target.value, saved);
    refresh();
  });
  for (const [button, input, add] of [
    ["open-chain", "chain-files", false],
    ["add-chain", "more-files", true],
  ]) {
    $(button).addEventListener("click", () => $(input).click());
    $(input).addEventListener("change", ({ target }) => {
      const files = [...target.files];
      target.value = ""; // so that the same file can be opened again
      if (files.length) tryOpening(() => openFiles(files, add));
    });
  }
  // Files can also be dropped anywhere on the page.
  addEventListener("dragover", (event) => {
    const files = event.dataTransfer.types.includes("Files");
    if (view === "quotes" && files) event.preventDefault();
  });
  addEventListener("drop", (event) => {
    const files = [...event.dataTransfer.files];
    if (view !== "quotes" || !files.length) return;
    event.preventDefault();
    tryOpening(() => openFiles(files, true));
  });
}
