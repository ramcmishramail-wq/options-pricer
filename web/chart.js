// Small SVG charts: axes, areas, bars, lines and labels, with a readout that
// follows the pointer or the arrow keys, and a table of the same numbers.
//
// A chart is described by an object:
//   x, y      { min, max, format } and, for x, a label. `format` turns a number
//             into text, given how many decimals the axis needs
//   rows      the data, [x, value, value, ...], for the readout and the table
//   columns   { name, format, color } for each entry of a row
//   legend    { name, color, area } for each mark that needs naming
//   areas     { points: [[x, low, high], ...], color }
//   bars      { from, to, value, color }
//   lines     { points: [[x, y], ...], color, width }
//   rules     { x or y, label }: dashed reference lines
//   notes     { x, y, text }: labels placed in the chart
//   dots      { x, y, color, label, side, ring }: a ring fits around a dot, and
//             both get smaller where many stand side by side
//   everyRow  whether the table lists every row, rather than a dozen of them

export function element(name, attributes = {}, ...children) {
  const node = document.createElement(name);
  for (const [key, value] of Object.entries(attributes)) {
    if (value != null && value !== false) node.setAttribute(key, value);
  }
  node.append(...children);
  return node;
}

function shape(name, attributes, text = "") {
  const node = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [key, value] of Object.entries(attributes)) {
    node.setAttribute(key, value);
  }
  node.textContent = text;
  return node;
}

const ruler = document.createElement("canvas").getContext("2d");
function textWidth(text, font = "13px Inter, system-ui, sans-serif") {
  ruler.font = font;
  return ruler.measureText(text).width;
}

/** The next round number: 1, 2, 2.5 or 5 with zeros. */
export function roundStep(rough) {
  const power = 10 ** Math.floor(Math.log10(rough));
  return [1, 2, 2.5, 5, 10].map((m) => m * power).find((s) => s >= rough * 0.999);
}

/** Round numbers from `min` to `max`, about `count` of them, as text. */
function ticks({ min, max, format }, count) {
  const step = roundStep((max - min) / Math.max(1, count));
  const near = (v) => Math.abs(v - Math.round(v)) < 1e-6;
  let digits = 0;
  while (digits < 9 && !near(step * 10 ** digits)) digits++;
  const out = [];
  for (let i = Math.ceil(min / step - 1e-9); i * step <= max + step * 1e-9; i++) {
    const at = i * step + 0; // turns -0 into 0
    out.push({ at, text: format(at, digits) });
  }
  return out;
}

export function draw(figure, spec) {
  figure.spec = spec;
  if (!figure.svg) build(figure);
  figure.svg.setAttribute("aria-label", figure.querySelector("figcaption").textContent);
  figure.legend.replaceChildren(
    ...(spec.legend ?? []).map(({ name, color, area }) =>
      element(
        "li",
        {},
        element("i", { class: area && "area", style: `--key:${color}` }),
        name,
      ),
    ),
  );
  render(figure);
  if (figure.table.open) fillTable(figure);
}

function build(figure) {
  figure.legend = element("ul", { class: "legend" });
  figure.svg = shape("svg", { role: "img", tabindex: 0 });
  figure.tip = element("div", { class: "tip", role: "status", hidden: "" });
  figure.table = element(
    "details",
    {},
    element("summary", {}, "Show the numbers"),
    element("div", { class: "scroll" }),
  );
  figure.append(figure.legend, figure.svg, figure.tip, figure.table);

  const { svg } = figure;
  const follow = (event) =>
    showNearest(figure, event.clientX - svg.getBoundingClientRect().left);
  svg.addEventListener("pointerdown", follow);
  svg.addEventListener("pointermove", follow);
  svg.addEventListener("pointerleave", () => hide(figure));
  svg.addEventListener("pointercancel", () => hide(figure));
  svg.addEventListener("blur", () => hide(figure));
  svg.addEventListener("keydown", (event) => {
    const direction = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!direction) return;
    event.preventDefault();
    const { rows } = figure.spec;
    const from = figure.at ?? Math.floor(rows.length / 2);
    const jump = direction * Math.ceil(rows.length / 60);
    show(figure, Math.min(rows.length - 1, Math.max(0, from + jump)));
  });
  figure.table.addEventListener("toggle", () => fillTable(figure));
  figure.resize = new ResizeObserver(() => render(figure));
  figure.resize.observe(svg);
  // Labels are measured, so measure again once the web font is in.
  document.fonts?.ready.then(() => render(figure));
}

function render(figure) {
  const { svg, spec } = figure;
  const width = svg.clientWidth;
  const height = svg.clientHeight;
  if (!width) return;
  hide(figure);

  const { x, y } = spec;
  const levels = ticks(y, height / 55);
  const left = 14 + Math.max(...levels.map(({ text }) => textWidth(text)));
  // Vertical rules carry their labels in a strip above the plot.
  const strip = spec.rules?.some((rule) => rule.x != null) ? 18 : 0;
  const [right, top, bottom] = [width - 6, 12 + strip, height - 46];
  const sx = (v) => left + ((v - x.min) / (x.max - x.min)) * (right - left);
  const sy = (v) => bottom - ((v - y.min) / (y.max - y.min)) * (bottom - top);
  figure.scale = { sx, sy, left, right, top, bottom, width };

  const out = [];
  const path = (points) =>
    "M" + points.map(([a, b]) => `${a.toFixed(1)},${b.toFixed(1)}`).join("L");
  const rule = (x1, y1, x2, y2, color, extra) =>
    out.push(shape("line", { x1, y1, x2, y2, stroke: color, ...extra }));
  // Keeps a centred label inside the chart.
  const label = (at, height, text, extra) => {
    const half = textWidth(text, "600 13px Inter, system-ui, sans-serif") / 2;
    const inside = Math.min(width - half - 2, Math.max(half + 2, at));
    out.push(
      shape("text", { x: inside, y: height, "text-anchor": "middle", ...extra }, text),
    );
  };

  for (const { at, text } of levels) {
    rule(left, sy(at), right, sy(at), "var(--rule)");
    out.push(
      shape("text", { x: left - 10, y: sy(at) + 4.5, "text-anchor": "end" }, text),
    );
  }

  for (const { points, color } of spec.areas ?? []) {
    const edge = points.map(([a, , high]) => [sx(a), sy(high)]);
    const back = points.map(([a, low]) => [sx(a), sy(low)]).reverse();
    out.push(shape("path", { d: path([...edge, ...back]) + "Z", fill: color }));
  }
  for (const { from, to, value, color } of spec.bars ?? []) {
    const tall = sy(y.min) - sy(value);
    if (tall < 0.5) continue;
    out.push(
      shape("rect", {
        x: sx(from) + 1,
        y: sy(value),
        width: Math.max(1, sx(to) - sx(from) - 2),
        height: tall,
        rx: Math.min(3, tall / 2),
        fill: color,
      }),
    );
  }

  const base = y.min < 0 && y.max > 0 ? 0 : y.min;
  rule(left, sy(base), right, sy(base), "var(--soft)");
  for (const { at, text } of ticks(x, (right - left) / 84)) {
    label(sx(at), bottom + 20, text);
  }
  label((left + right) / 2, height - 6, x.label);

  const dashed = { "stroke-dasharray": "6 4", "stroke-width": 1.5 };
  for (const { x: at, y: level, label: text } of spec.rules ?? []) {
    if (at != null) {
      rule(sx(at), top - 4, sx(at), bottom, "var(--soft)", dashed);
      label(sx(at), top - 9, text, { class: "strong" });
    } else {
      rule(left, sy(level), right, sy(level), "var(--soft)", dashed);
      const half = textWidth(text, "600 13px Inter, system-ui, sans-serif") / 2;
      label(left + half + 4, sy(level) - 7, text, { class: "strong" });
    }
  }
  for (const { points, color, width: stroke = 2.5 } of spec.lines ?? []) {
    if (points.length < 2) continue;
    out.push(
      shape("path", {
        d: path(points.map(([a, b]) => [sx(a), sy(b)])),
        fill: "none",
        stroke: color,
        "stroke-width": stroke,
        "stroke-linejoin": "round",
        "stroke-linecap": "round",
      }),
    );
  }
  for (const { x: at, y: level, text } of spec.notes ?? []) {
    label(sx(at), sy(level) + 4, text, { class: "strong" });
  }
  const dots = spec.dots ?? [];
  const apart = (right - left) / new Set(dots.map((dot) => dot.x)).size;
  const size = Math.min(1, Math.max(0.5, apart / 24));
  for (const { x: at, y: level, color, label: text, side, ring } of dots) {
    const look = ring
      ? { r: 7 * size, fill: "none", stroke: color, "stroke-width": 1.5 }
      : { r: 5.5 * size, fill: color, stroke: "var(--page)", "stroke-width": 2 * size };
    out.push(shape("circle", { cx: sx(at), cy: sy(level), ...look }));
    if (!text) continue;
    const reach = textWidth(text, "600 13px Inter, system-ui, sans-serif") + 12;
    const fits = side === "left" ? sx(at) - reach > left : sx(at) + reach < width;
    const onLeft = (side === "left") === fits;
    out.push(
      shape(
        "text",
        {
          x: sx(at) + (onLeft ? -10 : 10),
          y: sy(level) - 9,
          "text-anchor": onLeft ? "end" : "start",
          class: "strong",
        },
        text,
      ),
    );
  }

  figure.cursor = shape("g", {});
  svg.replaceChildren(...out, figure.cursor);
}

function showNearest(figure, px) {
  const { rows } = figure.spec;
  if (!rows.length) return;
  const distance = (row) => Math.abs(figure.scale.sx(row[0]) - px);
  let nearest = 0;
  rows.forEach((row, i) => {
    if (distance(row) < distance(rows[nearest])) nearest = i;
  });
  show(figure, nearest);
}

function show(figure, index) {
  const { spec, scale, tip, cursor } = figure;
  const { sx, sy, top, bottom, width } = scale;
  const row = spec.rows[index];
  if (!row) return;
  figure.at = index;
  const at = sx(row[0]);
  cursor.replaceChildren(
    shape("line", { x1: at, x2: at, y1: top, y2: bottom, stroke: "var(--ink)" }),
    ...spec.columns.flatMap(({ color, mark = true }, i) =>
      i && mark && Number.isFinite(row[i])
        ? shape("circle", { cx: at, cy: sy(row[i]), r: 4, fill: color ?? "var(--ink)" })
        : [],
    ),
  );
  const [head, ...rest] = spec.columns;
  tip.replaceChildren(
    `${head.name} ${head.format(row[0], row)}`,
    ...rest.flatMap(({ name, format, color }, i) => {
      if (!Number.isFinite(row[i + 1])) return [];
      const key = color ? [element("i", { style: `--key:${color}` })] : [];
      const value = element("b", {}, format(row[i + 1], row));
      return element("div", {}, ...key, value, ` ${name}`);
    }),
  );
  tip.hidden = false;
  tip.style.top = `${figure.svg.offsetTop + 6}px`;
  if (at > width / 2) {
    tip.style.left = "auto";
    tip.style.right = `${width - at + 12}px`;
  } else {
    tip.style.left = `${at + 12}px`;
    tip.style.right = "auto";
  }
}

function hide(figure) {
  figure.tip.hidden = true;
  figure.at = null;
  figure.cursor?.replaceChildren();
}

function fillTable(figure) {
  const { rows, columns, everyRow } = figure.spec;
  const every = everyRow ? 1 : Math.ceil(rows.length / 13);
  const cells = (name, texts) =>
    element("tr", {}, ...texts.map((text) => element(name, {}, text)));
  figure.table.lastChild.replaceChildren(
    element(
      "table",
      {},
      element(
        "thead",
        {},
        cells(
          "th",
          columns.map((c) => c.name),
        ),
      ),
      element(
        "tbody",
        {},
        ...rows
          .filter((_, i) => i % every === 0)
          .map((row) =>
            cells(
              "td",
              columns.map(({ format }, i) =>
                Number.isFinite(row[i]) ? format(row[i], row) : "",
              ),
            ),
          ),
      ),
    ),
  );
}
