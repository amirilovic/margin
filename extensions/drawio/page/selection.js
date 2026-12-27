// What the page tells Margin about the person's selection: a label for the chip, the page and cell
// ids for the agent, and a sentence about them. Pure, so node can test it. main.js builds the plain
// cell records from the live diagram.

const MAX_LABEL = 40;

// The first line of `text`, trimmed, cut at 40 characters with an ellipsis. Empty when there is none.
export function shorten(text) {
  const line = String(text || "").split(/\r\n|\r|\n/).map((l) => l.trim()).find((l) => l) || "";
  const chars = Array.from(line);
  return chars.length > MAX_LABEL ? chars.slice(0, MAX_LABEL).join("") + "…" : line;
}

// `cells` are the selected cells as `{ id, label, edge }` in the order the page lists them, `page`
// is `{ id, name }` with the id the file gives the page. Returns `{ label, address, about }`, or
// null when nothing is selected.
export function describe(cells, page, file) {
  if (!cells || !cells.length) return null;
  const one = cells[0];
  const label = cells.length === 1 ? shorten(one.label) || (one.edge ? "Connector" : "Shape") : `${cells.length} shapes`;
  const ids = cells.map((cell) => cell.id);
  const address = `page=${page.id} cells=${ids.join(",")}`;
  const about = `The person selected ${label} in ${file}, in the diagram editor: on the page with id ${page.id} ("${page.name}"), the mxCell elements with id ${ids.join(", ")}. Only these are selected.`;
  return { label, address, about };
}

// Posts a selection only when it differs from the last one sent.
export class Reporter {
  constructor() {
    this.last = undefined;
  }

  reset() {
    this.last = undefined;
  }

  next(description) {
    const message = description
      ? { t: "selection", label: description.label, address: description.address, about: description.about }
      : { t: "selection", range: null, label: "" };
    const key = JSON.stringify(message);
    if (key === this.last) return null;
    this.last = key;
    return message;
  }
}
