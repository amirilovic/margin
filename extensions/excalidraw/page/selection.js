// What the page tells Margin about the person's selection: a label for the chip, the ids of the
// selected elements for the agent, and a sentence about them. Pure, so node can test it.

const TYPE_WORDS = {
  rectangle: "Rectangle",
  ellipse: "Ellipse",
  diamond: "Diamond",
  arrow: "Arrow",
  line: "Line",
  freedraw: "Drawing",
  text: "Text",
  image: "Image",
  frame: "Frame",
  magicframe: "Frame",
  embeddable: "Embed",
  iframe: "Embed",
};

const MAX_LABEL = 40;

// The first line of `text`, trimmed, cut at 40 characters with an ellipsis. Empty when there is none.
export function shorten(text) {
  const line = String(text || "").split(/\r\n|\r|\n/).map((l) => l.trim()).find((l) => l) || "";
  const chars = Array.from(line);
  return chars.length > MAX_LABEL ? chars.slice(0, MAX_LABEL).join("") + "…" : line;
}

function labelOf(element, byId) {
  if (element.type === "text") {
    const own = shorten(element.text);
    if (own) return own;
  }
  const bound = (element.boundElements || []).find((b) => b && b.type === "text");
  if (bound) {
    const text = byId.get(bound.id);
    const label = text && shorten(text.text);
    if (label) return label;
  }
  if ((element.type === "frame" || element.type === "magicframe") && element.name) {
    const name = shorten(element.name);
    if (name) return name;
  }
  return TYPE_WORDS[element.type] || "Shape";
}

// `elements` is the scene's elements, `selectedIds` Excalidraw's `selectedElementIds` (an object
// that may still name deleted elements). Returns `{ label, address, about }`, or null when nothing
// in the scene is selected. The ids come in the order the scene has the elements.
export function describe(elements, selectedIds, file) {
  const live = (elements || []).filter((e) => e && !e.isDeleted);
  const byId = new Map(live.map((e) => [e.id, e]));
  const chosen = live.filter((e) => selectedIds && selectedIds[e.id]);
  if (!chosen.length) return null;
  const label = chosen.length === 1 ? labelOf(chosen[0], byId) : `${chosen.length} shapes`;
  const ids = chosen.map((e) => e.id);
  const address = ids.join(",");
  const about = `The person selected ${label} in ${file}, in the Excalidraw editor: the elements with id ${ids.join(", ")} in its "elements" array. Only these are selected.`;
  return { label, address, about };
}

// Posts a selection only when it differs from the last one sent, so a drag that fires onChange on
// every frame sends nothing.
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
