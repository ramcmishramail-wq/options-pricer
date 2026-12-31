// Checks the WebAssembly build, and the page itself in Chrome if it is installed.
// Run ./build.sh first, then: node --test test.js

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import { test } from "node:test";
import { loadPricer, PricingError } from "./pricer.js";

const file = (name) => readFile(new URL(name, import.meta.url));
const pricer = await loadPricer(await file("options_pricer.wasm"));

function close(got, want, tolerance, what) {
  assert.ok(Math.abs(got - want) <= tolerance, `${what}: got ${got}, want ${want}`);
}

test("European prices match the textbook", () => {
  // Hull: S=42, K=40, r=10%, vol=20%, six months. Call 4.76, put 0.81.
  const [call, , delta] = pricer.quote(0, 0, 42, 40, 0.5, 0.2, 0.1, 0);
  const [put] = pricer.quote(1, 0, 42, 40, 0.5, 0.2, 0.1, 0);
  close(call, 4.76, 0.005, "call");
  close(put, 0.81, 0.005, "put");
  close(delta, 0.7791, 0.0001, "delta");
});

test("every method agrees on an American put", () => {
  // Longstaff and Schwartz (2001), table 1: 4.478 with 50 exercise dates a year.
  const contract = [1, 1, 36, 40, 1, 0.2, 0.06, 0];
  const [price, european, , , vega, , rho] = pricer.quote(...contract);
  close(price, 4.486674, 1e-6, "boundary");
  assert.ok(european < price);
  for (const method of [0, 1, 2, 3, 4]) {
    const [value, error] = pricer.price_by(method, ...contract);
    close(value, price, 0.015 + 3 * error, `method ${method}`);
  }

  // Vega and rho come from differences: compare with wider ones.
  const bump = (vol, rate) => pricer.quote(1, 1, 36, 40, 1, vol, rate, 0)[0];
  close(vega, (bump(0.201, 0.06) - bump(0.199, 0.06)) / 0.002, 1e-3, "vega");
  close(rho, (bump(0.2, 0.061) - bump(0.2, 0.059)) / 0.002, 1e-2, "rho");

  const [vol] = pricer.implied(1, 1, 36, 40, 1, 0.06, 0, price);
  close(vol, 0.2, 1e-9, "implied volatility");
});

test("curves run from one end to the other", () => {
  const curve = pricer.value_curve(1, 1, 100, 0.25, 0.25, 0.05, 0, 50, 150, 11);
  assert.equal(curve.length, 33);
  assert.deepEqual([curve[0], curve[30]], [50, 150]);
  // Deep in the money the put is exercised at once.
  assert.deepEqual([curve[1], curve[2]], [50, 50]);

  const boundary = pricer.exercise_boundary(1, 100, 0.25, 0.25, 0.05, 0, 9);
  assert.equal(boundary.length, 18);
  assert.deepEqual(boundary.slice(0, 2), [0, 100]);
  const [yearsLeft, spot] = boundary.slice(-2);
  close(yearsLeft, 0.25, 1e-12, "today");
  assert.ok(spot > 80 && spot < 90);
  // A call without dividends is never exercised early.
  assert.deepEqual(pricer.exercise_boundary(0, 100, 0.25, 0.25, 0.05, 0, 9), []);
});

test("an iron condor adds up", () => {
  const legs = [4, 80, 90, 110, 120, 0.25];
  const [cost, best, worst, chance, , , , , , low, high] = pricer.strategy(
    ...legs,
    100,
    0.25,
    0,
    0,
  );
  close(best, -cost, 1e-12, "largest profit");
  close(best + worst, 10, 1e-12, "width of a wing");
  close(low, 90 + cost, 1e-9, "lower break-even");
  close(high, 110 - cost, 1e-9, "upper break-even");
  close(chance, 0.681, 0.001, "chance of profit");
  const [, end] = pricer.strategy_curve(...legs, 100, 0.25, 0, 0, 100, 100, 1);
  close(end, best, 1e-12, "profit in the middle");
});

test("hedging more often narrows the result", () => {
  const spread = (times) =>
    pricer.hedge(0, 100, 100, 0.25, 0.2, 0.05, 0, times, 0.2, 0, 4000)[2];
  close(spread(16) / spread(64), 2, 0.2, "error when hedging four times as often");
  const [, mean, , , worst, best, , ...results] = pricer.hedge(
    0,
    100,
    100,
    0.25,
    0.2,
    0.05,
    0,
    20,
    0.2,
    0,
    4000,
  );
  assert.equal(results.length, 4000);
  assert.ok(worst < mean && mean < best);
  assert.ok(results.every((r, i) => i === 0 || r >= results[i - 1]));
});

test("a smile appears only when volatility moves", () => {
  const vols = (xi) =>
    pricer.smile(0.04, 2, 0.04, xi, -0.7, 0.5, 80, 120, 3).filter((_, i) => i % 2);
  for (const vol of vols(0.001)) close(vol, 0.2, 1e-3, "flat");
  const [low, middle, high] = vols(0.6);
  assert.ok(low > middle && middle > high);

  const rows = pricer.density(0.04, 2, 0.04, 0.6, -0.7, 0.5, 20, 220, 101);
  const total = (column) =>
    rows.reduce((sum, v, i) => sum + (i % 5 === column ? v : 0), 0);
  close(total(1), 1, 1e-3, "all chances with the smile");
  close(total(2), 1, 1e-3, "all chances with one volatility");
});

test("trees converge", () => {
  const [exact, ...rows] = pricer.convergence(0, 0, 100, 95, 1, 0.2, 0.05, 0, 100, 101);
  const [, , , steps, textbook, centred] = rows;
  assert.equal(steps, 101);
  close(centred, exact, 1e-3, "Leisen-Reimer");
  close(textbook, exact, 5e-2, "Cox-Ross-Rubinstein");
});

test("the sample quotes give a clean surface", async () => {
  pricer.write_text(await file("sample_chain.csv").then(String));
  const [undated, source, unpriced, ...quotes] = pricer.open_chain(0);
  assert.deepEqual([undated, source, unpriced, quotes.length], [0, 0, 0, 4 * 66]);
  assert.deepEqual(quotes.slice(0, 4), [0, 75, 0.25, 25.61]);
  const [rate, dividend] = [0.04, 0.01];
  const screened = pricer.screen_chain(100, rate, dividend);
  assert.equal(screened.length, 2 * 66);
  assert.ok(screened.every(Number.isFinite));
  // At each strike, only the option out of the money counts.
  assert.equal(screened.filter((v, i) => i % 2 && v === 0).length, 33);
  assert.equal(screened.filter((v, i) => i % 2 && v === 1).length, 33);
  const slices = pricer.fit_chain();
  assert.deepEqual([slices[0], slices[2], slices[4]], [0.25, 0.5, 1]);
  for (const i of [1, 3, 5]) assert.ok(slices[i] < 2e-3);
  assert.deepEqual(pricer.surface_arbitrage(), []);
  const [strike, vol] = pricer.surface_curve(0.25, 100, 100, 1);
  close(vol, screened[2 * 10], 2e-3, `volatility at ${strike}`);

  // Between two expiries, the price comes from the volatility there.
  const [, between] = pricer.surface_curve(0.4, 97, 97, 1);
  const [call] = pricer.quote(0, 0, 100, 97, 0.4, between, rate, dividend);
  close(pricer.surface_price(0, 97, 0.4)[0], call, 1e-9, "a call nobody quotes");

  // A bet that pays 1 below a level is a narrow put spread, grown by interest.
  const put = (strike) => pricer.surface_price(1, strike, 0.25)[0];
  const chance = ((put(90.01) - put(89.99)) / 0.02) * Math.exp(0.04 * 0.25);
  close(pricer.surface_curve(0.25, 90, 90, 1)[2], chance, 1e-5, "chance below 90");
  close(pricer.surface_quantile(chance, 0.25)[0], 90, 1e-3, "level for that chance");
});

test("the table of an exchange needs only its expiry", async () => {
  pricer.write_text(await file("sample_table.csv").then(String));
  // Without it, the prices can be counted, but nothing more.
  const [lacking, , , , , expiry, ...others] = pricer.open_chain(0);
  assert.deepEqual([lacking, expiry, others.length], [1, 0, 4 * 77 - 3]);
  assert.throws(() => pricer.chain_spot(), PricingError);
  const [undated, source, unpriced, ...list] = pricer.open_chain(30 / 365);
  assert.deepEqual([undated, source, unpriced, list.length], [1, 1, 5, 4 * 77]);
  const [spot] = pricer.chain_spot();
  close(spot, 24_012.35, 30, "spot");
  const [, pairs, , rate, dividend, error, , , forward] = pricer.chain_parity(spot);
  assert.equal(pairs, 36);
  close(rate, 0.065, 2 * error, "rate");
  close(dividend, 0, 1e-5, "dividend yield");
  close(forward, 24_117.2, 0.5, "forward price");

  // Two prices are old on purpose.
  assert.deepEqual(wrongPrices(spot, list), [
    [1, 23_300, 30],
    [0, 24_900, 30],
  ]);
  const [years, typical] = pricer.fit_chain();
  close(years, 30 / 365, 1e-12, "expiry");
  assert.ok(typical < 5e-4);
});

/** Type, strike and days left of the prices that are not to be trusted. */
function wrongPrices(spot, list) {
  // What the rates are, the quotes have to tell.
  const roles = pricer.screen_chain(spot, NaN, NaN).filter((_, i) => i % 2);
  return roles.flatMap((role, i) => {
    const [put, strike, years] = list.slice(4 * i);
    return role === 2 ? [[put, strike, Math.round(365 * years)]] : [];
  });
}

test("the tables of several expiries are read together", async () => {
  const [near, far] = await Promise.all(
    ["sample_table.csv", "sample_table_later.csv"].map((name) => file(name).then(String)),
  );
  pricer.write_text(`${near}\nExpiry 58d\n${far}`);
  const [undated, , unpriced, ...list] = pricer.open_chain(30 / 365);
  assert.deepEqual([undated, unpriced, list.length], [1, 11, 4 * 125]);
  // With two expiries, the prices tell more about dividends and the share price.
  const [spot] = pricer.chain_spot();
  close(spot, 24_012.35, 3, "spot");
  assert.deepEqual(wrongPrices(spot, list), [
    [1, 23_300, 30],
    [0, 24_900, 30],
    [0, 25_000, 58],
  ]);
  const [first, , second] = pricer.fit_chain();
  assert.deepEqual([first, second], [30 / 365, 58 / 365]);
  assert.deepEqual(pricer.surface_arbitrage(), []);

  // Every expiry has the forward price of its own calls and puts: with that strike,
  // both cost the same.
  const rates = pricer.chain_parity(spot);
  for (const [years, , forward] of [rates.slice(6), rates.slice(12)]) {
    const [call, put] = [0, 1].map((k) => pricer.surface_price(k, forward, years)[0]);
    close(call, put, 1e-6, `call and put for ${years}`);
  }
  // Rates that somebody knows replace them.
  pricer.screen_chain(spot, 0.05, 0.05);
  pricer.fit_chain();
  const [call, put] = [0, 1].map((k) => pricer.surface_price(k, spot, 0.1)[0]);
  close(call, put, 1e-6, "call and put without growth");
});

test("calls and puts give the rates away", async () => {
  const sample = String(await file("sample_chain.csv"));
  pricer.write_text(sample);
  pricer.open_chain(0);
  close(pricer.chain_spot()[0], 100, 0.02, "spot");
  const [first, pairs, , rate, dividend, error, ...expiries] = pricer.chain_parity(100);
  assert.deepEqual([first, pairs, expiries.length], [0, 33, 3 * 6]);
  close(rate, 0.04, 2 * error, "rate");
  close(dividend, 0.01, 2 * error, "dividend yield");
  assert.ok(error < 2e-4);
  assert.deepEqual(pricer.chain_suspects(100), []);

  pricer.write_text(sample.replace("call,105,0.25,2.13", "call,105,0.25,2.63"));
  pricer.open_chain(0);
  const [strike, years, gap, ...rest] = pricer.chain_suspects(100);
  assert.deepEqual([strike, years, rest], [105, 0.25, []]);
  close(gap, 0.5, 0.02, "gap");
});

test("a book is priced, stressed and explained", async () => {
  pricer.write_text(await file("sample_book.csv").then(String));
  const book = pricer.read_book(100, 0.04, 0.01);
  assert.equal(book.length, 8 * 13);
  // The first line is 250 shares, and no volatility had to be borrowed.
  assert.deepEqual(book.slice(0, 10), [2, 0, 0, 0, 250, 100, 0, 0, 25_000, 250]);
  assert.ok(book.every((v, i) => i % 13 !== 7 || v === 0));

  const week = 7 / 365;
  const row = pricer.book_profits(1.25, week, 0.8, 1.2, 9);
  const [change, ...parts] = pricer.book_explained(0.9, 1.25, week);
  close(row[2], change, 1e-9, "the same scenario");
  close(
    parts.reduce((sum, part) => sum + part, 0),
    change,
    1e-9,
    "the parts",
  );
  close(pricer.book_profits(1, 0, 1, 1, 1)[0], 0, 1e-9, "no change");

  const [vol, loss, average] = pricer.book_risk(week, 0.01);
  close(vol, 0.216, 1e-3, "average volatility");
  assert.ok(loss > 3000 && average > loss && average < 5000);
});

test("refused inputs explain themselves", () => {
  const refuses = (call, message) =>
    assert.throws(call, (e) => e instanceof PricingError && message.test(e.message));
  refuses(() => pricer.quote(0, 0, -5, 100, 1, 0.2, 0, 0), /spot is -5/);
  refuses(
    () => pricer.price_by(1, 0, 1, 100, 150, 9, 0.001, 0.5, 0),
    /volatility is too low/,
  );
  refuses(() => pricer.implied(0, 0, 100, 100, 1, 0, 0, 200), /no volatility/);
  refuses(() => pricer.strategy(1, 110, 90, 0, 0, 1, 100, 0.2, 0, 0), /above the strike/);
  pricer.write_text("type,strike,expiry,price\ncall,ten,1,2");
  refuses(() => pricer.open_chain(0), /line 2: strike `ten`/);
  // The quotes from before are gone.
  refuses(() => pricer.fit_chain(), /no quotes/);
  refuses(() => pricer.chain_parity(100), /./);
  refuses(() => pricer.chain_spot(), /./);
  refuses(() => pricer.surface_arbitrage(), /no volatility surface/);
  assert.deepEqual(pricer.screen_chain(100, 0, NaN), []);
  refuses(() => pricer.read_book(100, 0, 0), /the header must be type,style/);
  refuses(() => pricer.book_risk(1, 0.01), /no book/);
});

const VIEWS = {
  option: /This American put is worth 7\.32/,
  portfolio: /A bad week costs this book 3,\d{3} or more/,
  strategy: /This iron condor makes money between 90\.72 and 109\.28/,
  hedging: /Hedged daily, 9 results in 10 fall between .1\.\d\d and 0\.\d\d/,
  smile: /Low strikes carry 25% volatility, high strikes 14%/,
  quotes: /^The market expects 87 to 113 in 3 months$/,
  methods: /Five methods agree to within 0\.00\d/,
};
const chrome = ["google-chrome", "chromium", "chromium-browser"].find(
  (name) => spawnSync(name, ["--version"]).status === 0,
);

test(
  "the page works in Chrome",
  { skip: !chrome && "no Chrome", timeout: 60_000 },
  async (t) => {
    const page = await openPage(t);

    for (const [view, expected] of Object.entries(VIEWS)) {
      await t.test(`the ${view} view shows its result`, async () => {
        const { headline, html } = await page.act(view, `click('nav [href="#${view}"]')`);
        assert.match(headline, expected);
        assert.doesNotMatch(html, /NaN|undefined|Infinity/);
      });
    }

    await t.test("a new input gives a new result", async () => {
      await page.act("option", `click('nav [href="#option"]')`);
      const { headline } = await page.act("option", `type("vol", 40); click("#put-0")`);
      const [call] = pricer.quote(0, 1, 100, 105, 90 / 365, 0.4, 0.05, 0);
      assert.equal(headline, `This American call is worth ${call.toFixed(2)}`);
    });

    await t.test("a wrong input is explained and changes nothing", async () => {
      const before = await page.act("option", "");
      const after = await page.act("option", `type("vol", -5)`);
      assert.match(after.text, /Enter a number from/);
      assert.equal(after.headline, before.headline);
      await page.act("option", `type("vol", 40)`);
    });

    await t.test("one method that has no price does not hide the others", async () => {
      const inputs = `type("vol", 1); type("rate", 50)`;
      const { headline, text } = await page.act(
        "methods",
        `click('nav [href="#methods"]'); ${inputs}`,
      );
      assert.match(headline, /^(Three|Four) methods agree/);
      assert.match(text, /no price\s+The volatility is too low/);
      await page.act(
        "option",
        `click('nav [href="#option"]'); type("vol", 40); type("rate", 5)`,
      );
    });

    await t.test("the inputs survive a reload", async () => {
      const before = await page.act("option", "");
      await page.open();
      assert.equal((await page.act("option", "")).headline, before.headline);
    });

    await t.test("the rates can be read from the quotes", async () => {
      const before = await page.act("quotes", `click('nav [href="#quotes"]')`);
      const inputs = `type("chainRate", 1); type("chainDividend", 1)`;
      const wrong = await page.act("quotes", inputs);
      assert.match(wrong.text, /disagree by about 7\.\d points.+ rate of 4\.00%/);
      const { headline } = await page.act("quotes", `click("#use-rates")`);
      assert.equal(headline, before.headline);
    });

    await t.test("the chances follow the expiry and the two prices", async () => {
      const year = await page.act("quotes", `click("#endExpiry-2")`);
      assert.equal(year.headline, "The market expects 74 to 128 in 1 year");
      assert.match(
        year.text,
        /between 74 and 128 is 80%\. Below it is 10%, and above 10%/,
      );
      const inputs = `type("endLow", 110); type("endHigh", 90)`;
      const { headline, text } = await page.act("quotes", inputs);
      assert.equal(headline, year.headline);
      assert.match(text, /between 90 and 110 is 35%\. Below it is 25%, and above 40%\./);
    });

    await t.test("the sample tables have two expiries", async () => {
      const { headline, text } = await page.act("quotes", `click("#sample-table")`);
      assert.equal(headline, "The market expects 22,900 to 25,200 in 1 month");
      assert.match(text, /1 month\s+58 days\s+Chance of each final share price/);
      assert.match(text, /125 made-up prices read for 2 expiries, each halfway/);
      assert.match(text, /within 0\.0\d points of volatility of 9 prices in 10/);
      assert.match(text, /the 23,300 put in 1 month looks old or wrong/);
      assert.match(text, /the 24,900 call in 1 month looks old or wrong/);
      assert.match(text, /the 25,000 call in 58 days looks old or wrong/);
    });

    await t.test("the table of an exchange needs only its expiry", async () => {
      const table = `[["table.csv", await sample("sample_table.csv")]]`;
      const asked = await page.act("quotes", `await open("chain-files", ${table})`);
      assert.equal(asked.headline, "When do these options expire?");
      assert.match(asked.text, /77 prices read/);
      const answered = await page.act("quotes", `type("chainDays", 30)`);
      assert.equal(answered.headline, "The market expects 22,900 to 25,200 in 1 month");
      await page.open();
      const reloaded = await page.act("quotes", `click('nav [href="#quotes"]')`);
      assert.equal(reloaded.headline, answered.headline);
      assert.match(reloaded.text, /77 prices read/);
    });

    await t.test("a share price that cannot be right is questioned", async () => {
      const typo = await page.act("quotes", `type("chainSpot", 2400)`);
      assert.equal(typo.headline, "Is the share price right?");
      assert.match(typo.text, /point to about 24,0\d0, not 2,400\./);
      const near = await page.act("quotes", `type("chainSpot", 24500)`);
      assert.match(near.headline, /^The market expects/);
      assert.match(near.text, /The quotes point to about 24,0\d0\./);
    });

    await t.test("an expiry with few strikes does not stop the others", async () => {
      const { headline, text } = await page.act(
        "quotes",
        `const list = await (await fetch("sample_chain.csv")).text();
        const others = /^(call|put),(?!100,)\\d+,0\\.5,.*\\n/gm;
        type("chain", list.replace(others, "")); click("#use-rates")`,
      );
      assert.equal(headline, "The market expects 87 to 113 in 3 months");
      assert.match(text, /3 months\s+1 year\s+Chance of each final share price/);
      assert.match(text, /46 made-up prices read for 3 expiries/);
      assert.match(text, /Too few strikes for a curve of its own: 6 months/);
      assert.doesNotMatch(text, /old or wrong, so/);
    });

    await t.test(
      "files with the expiry in their names can be opened together",
      async () => {
        const [near, far] = ["28-Jan-2027", "25-Feb-2027"].map(
          (date) => `option-chain-ED-NIFTY-${date}.csv`,
        );
        const january = `["${near}", await sample("sample_table.csv")]`;
        const february = `["${far}", await sample("sample_table_later.csv")]`;
        const both = await page.act(
          "quotes",
          `await open("chain-files", [${february}, ${january}])`,
        );
        assert.match(both.text, /125 prices read for 2 expiries/);
        const read = `answer = [value("chainDays"), value("chain-expiry"), value("chain")]`;
        const [days, date, box] = (await page.act("quotes", read)).answer;
        assert.deepEqual([days, date], ["29.1", "2027-01-28"]);
        assert.match(box, /^CALLS[^]+\n# 25 February 2027\nExpiry 57\.1d\nCALLS/);

        // One after the other gives the same.
        const one = await page.act("quotes", `await open("chain-files", [${january}])`);
        assert.match(one.text, /77 prices read,/);
        const next = await page.act("quotes", `await open("more-files", [${february}])`);
        assert.equal(next.headline, both.headline);
        assert.match(next.text, /125 prices read for 2 expiries/);
        const twice = await page.act("quotes", `await open("more-files", [${february}])`);
        assert.match(twice.text, /Two of these tables have the same expiry/);
        assert.equal(twice.headline, both.headline);
      },
    );

    await t.test("files without an expiry are not mixed up", async () => {
      const { text } = await page.act(
        "quotes",
        `const [near, far] = [await sample("sample_table.csv"), await sample("sample_table_later.csv")];
        await open("chain-files", [["a.csv", near], ["b.csv", far]])`,
      );
      assert.match(text, /Nothing says when the options in a\.csv and b\.csv expire/);
    });

    await t.test("a pasted table joins the others or replaces a sample", async () => {
      await page.act("quotes", `click("#sample-chain")`);
      const first = await page.act(
        "quotes",
        `await paste(await sample("sample_table.csv"))`,
      );
      assert.equal(first.headline, "When do these options expire?");
      const alone = await page.act("quotes", `type("chainDays", 30)`);
      assert.match(alone.text, /77 prices read,/);
      const next = await page.act(
        "quotes",
        `await paste(await sample("sample_table_later.csv"))`,
      );
      assert.equal(next.headline, "When do these options expire?");
      assert.match(next.text, /The table on top does not say/);
      const { headline, text } = await page.act("quotes", `type("chainDays", 58)`);
      assert.equal(headline, "The market expects 22,900 to 25,200 in 1 month");
      assert.match(text, /125 prices read for 2 expiries/);
      await page.act("quotes", `click("#sample-chain")`);
    });

    await t.test("quotes that cannot be read say where the problem is", async () => {
      const quotes = "type,strike,expiry,price\\ncall,100,0.25,oops";
      const { text } = await page.act(
        "quotes",
        `click('nav [href="#quotes"]'); type("chain", "${quotes}")`,
      );
      assert.match(text, /line 2/i);
    });

    assert.deepEqual(page.errors, []);
  },
);

/** Helpers for the scripts that `act` runs inside the page. */
const HELPERS = `
  const click = (selector) => document.querySelector(selector).click();
  const type = (id, value) => {
    const input = document.getElementById(id);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const value = (id) => document.getElementById(id).value;
  const sample = async (name) => {
    const text = await (await fetch(name)).text();
    return text.replace(/^#.*\\n/, "");
  };
  // Files saved on a Wednesday at noon, 29 days and 3.5 hours before 28 January.
  const open = async (id, files) => {
    const [input, note] = [id, "chain-read"].map((id) => document.getElementById(id));
    const chosen = new DataTransfer();
    for (const [name, text] of files) {
      const lastModified = new Date(2026, 11, 30, 12).getTime();
      chosen.items.add(new File([text], name, { lastModified }));
    }
    note.textContent = "";
    input.files = chosen.files;
    input.dispatchEvent(new Event("change"));
    while (!note.textContent) await wait();
  };
  const paste = async (text) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text", text);
    const event = new ClipboardEvent("paste", { clipboardData, cancelable: true });
    document.getElementById("chain").setSelectionRange(9, 9);
    document.getElementById("chain").dispatchEvent(event);
    await wait();
  };
  const ready = (view) =>
    document.querySelector("main:not([hidden], [aria-busy])") &&
    document.querySelector("nav [aria-current]")?.hash === "#" + view;
`;

/** Serves this folder and opens it in Chrome, which is driven through its debugging pipe. */
async function openPage(t) {
  const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript" };
  const server = createServer(async (request, response) => {
    const name = request.url === "/" ? "index.html" : request.url.slice(1);
    const body = await file(name).catch(() => null);
    const type = types[extname(name)] ?? "application/octet-stream";
    response.writeHead(body ? 200 : 404, { "Content-Type": type }).end(body);
  });
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));

  const profile = await mkdtemp(join(tmpdir(), "options-lab-"));
  const flags = ["--headless=new", "--no-sandbox", "--disable-gpu", "--lang=en-US"];
  const browser = spawn(
    chrome,
    [...flags, "--remote-debugging-pipe", `--user-data-dir=${profile}`],
    { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] },
  );
  const closed = new Promise((done) => browser.on("close", done));
  t.after(async () => {
    browser.kill();
    await closed;
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 5 });
  });

  // Messages in both directions are JSON, each ended by a zero byte.
  const [, , , input, output] = browser.stdio;
  const waiting = new Map();
  const errors = [];
  let unread = "";
  output.setEncoding("utf8").on("data", (data) => {
    const messages = (unread + data).split("\0");
    unread = messages.pop();
    for (const { id, method, params, result, error } of messages.map(JSON.parse)) {
      if (method === "Runtime.exceptionThrown") {
        errors.push(params.exceptionDetails.exception?.description);
      }
      waiting.get(id)?.(error ? Promise.reject(new Error(error.message)) : result);
      waiting.delete(id);
    }
  });
  let [count, sessionId] = [0, undefined];
  const send = (method, params) =>
    new Promise((answer) => {
      waiting.set(++count, answer);
      input.write(`${JSON.stringify({ id: count, method, params, sessionId })}\0`);
    });

  const open = () =>
    send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/` });
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  ({ sessionId } = await send("Target.attachToTarget", { targetId, flatten: true }));
  await send("Runtime.enable");
  await open();

  /** Runs a script in the page, and returns what `view` shows once it has settled. */
  async function act(view, script) {
    const { result, exceptionDetails } = await send("Runtime.evaluate", {
      expression: `(async () => {
        ${HELPERS}
        const wait = () => new Promise((next) => setTimeout(next, 10));
        while (!ready(document.querySelector("nav [aria-current]")?.hash.slice(1))) await wait();
        let answer;
        ${script};
        while (!ready("${view}")) await wait();
        return {
          answer,
          headline: document.querySelector("h1").textContent,
          text: document.body.innerText,
          html: document.body.outerHTML,
        };
      })()`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description);
    return result.value;
  }
  return { act, errors, open };
}
