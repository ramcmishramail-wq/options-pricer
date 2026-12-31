// Finds and builds the parts of the page.

export const $ = (id) => document.getElementById(id);

/** Creates an element. Attributes that are null or false are left out. */
export function element(name, attributes = {}, ...children) {
  const node = document.createElement(name);
  for (const [key, value] of Object.entries(attributes)) {
    if (value != null && value !== false) node.setAttribute(key, value);
  }
  node.append(...children);
  return node;
}

/** The sentence at the top, and the smaller one below it. */
export function headline(title, summary) {
  $("headline").textContent = title;
  $("summary").textContent = summary;
}

/** Key figures, each with a name, a value and a line of explanation. */
export function figures(place, items) {
  $(place).replaceChildren(
    ...items.map(([name, value, text]) =>
      element(
        "div",
        {},
        element("dt", {}, name),
        element("dd", { class: "value" }, value),
        element("dd", {}, text),
      ),
    ),
  );
}

/** Adds radio buttons, one for each value and its text. */
export function addChoices(place, name, options) {
  for (const [value, text] of options) {
    const input = element("input", {
      type: "radio",
      name,
      value,
      id: `${name}-${value}`,
    });
    $(place).append(element("label", {}, input, text));
  }
}

/** Adds menus without choices. `showMenu` fills them. */
export function addMenus(place, menus) {
  for (const [id, name] of menus) {
    const box = element("div", { class: "box" }, element("select", { id, name }));
    $(place).append(
      element("div", { class: "field" }, element("label", { for: id }), box),
    );
  }
}

/** Gives a menu its label and its choices, or hides it if there is no label. */
export function showMenu(id, label, options, chosen) {
  const menu = $(id);
  menu.closest(".field").hidden = !label;
  if (!label) return;
  menu.closest(".field").querySelector("label").textContent = label;
  const text = JSON.stringify(options);
  if (menu.dataset.options !== text) {
    menu.dataset.options = text;
    menu.replaceChildren(
      ...options.map(([value, name]) => element("option", { value }, name)),
    );
  }
  menu.value = chosen;
}
