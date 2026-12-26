// The structure of a .drawio file: its pages and the cells of every uncompressed page, with the
// character range of each, and the edit that writes changed cells back as one range.
import { XmlError, scan, tokens } from "./xml.js";

const CELL_TAGS = new Set(["mxCell", "object", "UserObject", "Object"]);

// Byte offsets are what Margin speaks. The rest of this page works in string indexes.
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

export function byteOffset(text, index) {
  return encoder.encode(text.slice(0, index)).length;
}

export function charIndex(text, offset) {
  return decoder.decode(encoder.encode(text).slice(0, offset)).length;
}

// Copied from extensions/html/source.js (applyEdit): splices `[start, end, replacement]`, byte
// offsets, into `text`.
export function applyEdit(text, [start, end, replacement]) {
  const bytes = encoder.encode(text);
  return decoder.decode(bytes.slice(0, start)) + replacement + decoder.decode(bytes.slice(end));
}

export class DocError extends Error {
  constructor(message, line) {
    super(message);
    this.line = line;
  }
}

/**
 * The pages of `text`. Each is `{ id, name, compressed, element, graph }`. `graph` is for an
 * uncompressed page and holds `{ element, root, cells }`, a cell being `{ key, id, start, end }`.
 * Throws an XmlError or DocError, both with a line.
 */
export function parseDoc(text) {
  const top = scan(text);
  const pages = [];
  if (top.name === "mxfile") {
    for (const child of top.children) {
      if (child.name !== "diagram") continue;
      const model = child.children.find((c) => c.name === "mxGraphModel");
      pages.push({
        id: child.attrs.id ?? "",
        name: child.attrs.name ?? "",
        compressed: !model,
        element: child,
        graph: model ? graphOf(text, model) : null,
      });
    }
  } else if (top.name === "mxGraphModel") {
    pages.push({ id: "", name: "Page-1", compressed: false, element: null, graph: graphOf(text, top) });
  } else {
    throw new DocError(`the file starts with <${top.name}>, not <mxfile> or <mxGraphModel>`, 1);
  }
  if (pages.length === 0 && top.name === "mxfile") {
    // An mxfile with no diagram is a file that draw.io can open as a new diagram.
    return { top, pages, text };
  }
  return { top, pages, text };
}

function graphOf(text, model) {
  const root = model.children.find((c) => c.name === "root");
  if (!root) throw new DocError("an <mxGraphModel> has no <root>", 1);
  const cells = [];
  root.children.forEach((child, i) => {
    const id = CELL_TAGS.has(child.name) && child.attrs.id !== undefined ? child.attrs.id : null;
    cells.push({ key: id ?? `#${i}`, id, start: child.start, end: child.end });
  });
  return { element: model, root, cells, inner: text.slice(model.start, model.end) };
}

/** The page's graph model as text, for the page to decode, or null for a compressed page. */
export function graphText(doc, index) {
  const page = doc.pages[index];
  return page && page.graph ? page.graph.inner : null;
}

// What an uncompressed page's text looks like, so a new cell is written the same way.
export function styleOf(text, graph) {
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  const cells = graph.cells;
  const gaps = gapsOf(text, graph);
  const pretty = gaps.some((gap) => gap.includes("\n")) || cells.some((c) => text.slice(c.start, c.end).includes("\n"));
  const pick = cells.length >= 2 ? gaps[1] : gaps[0];
  let sep = "";
  let indent = "";
  if (pretty) {
    if (cells.length > 0) {
      sep = pick.includes("\n") ? pick : eol + pick;
      indent = sep.slice(sep.lastIndexOf("\n") + 1);
    } else {
      const closing = gaps[0];
      const close = closing.slice(closing.lastIndexOf("\n") + 1);
      indent = close + "  ";
      sep = eol + indent;
    }
  }
  let unit = "  ";
  for (const cell of cells) {
    const body = text.slice(cell.start, cell.end);
    const lines = body.split(/\r?\n/);
    if (lines.length > 1) {
      const m = /^[ \t]*/.exec(lines[1])[0];
      if (m.length > indent.length) unit = m.slice(indent.length);
      break;
    }
  }
  const spaceSelfClose = cells.some((c) => /\s\/>/.test(text.slice(c.start, c.end)));
  return { eol, pretty, sep, indent, unit, selfClose: spaceSelfClose ? " />" : "/>" };
}

// The text before, between and after the cells: n + 1 gaps for n cells.
function gapsOf(text, graph) {
  const cells = graph.cells;
  const rootOpen = graph.root.openEnd;
  const rootClose = graph.root.closeStart;
  if (cells.length === 0) return [text.slice(rootOpen, rootClose)];
  const gaps = [text.slice(rootOpen, cells[0].start)];
  for (let i = 1; i < cells.length; i++) gaps.push(text.slice(cells[i - 1].end, cells[i].start));
  gaps.push(text.slice(cells[cells.length - 1].end, rootClose));
  return gaps;
}

// The editor's serializer writes attributes in alphabetical order. The desktop app writes them in
// this order, which is how most files read, so a cell that was changed keeps looking like its
// neighbours.
const ATTRIBUTE_ORDER = {
  mxCell: ["id", "value", "style", "vertex", "edge", "connectable", "collapsed", "visible", "parent", "source", "target"],
  mxGeometry: ["x", "y", "width", "height", "relative", "as"],
  mxPoint: ["x", "y", "as"],
  object: ["label", "id"],
  UserObject: ["label", "id"],
};

function reorderAttributes(tag) {
  const match = /^<([A-Za-z][^\s/>]*)((?:\s+[^\s=]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>$/.exec(tag);
  if (!match || !ATTRIBUTE_ORDER[match[1]]) return tag;
  const order = ATTRIBUTE_ORDER[match[1]];
  const attrs = [...match[2].matchAll(/([^\s=]+)\s*=\s*("[^"]*"|'[^']*')/g)].map((m, i) => ({ name: m[1], text: `${m[1]}=${m[2]}`, rank: order.includes(m[1]) ? order.indexOf(m[1]) : order.length + i }));
  attrs.sort((a, b) => a.rank - b.rank);
  return `<${match[1]}${attrs.map((a) => " " + a.text).join("")}${match[3]}>`;
}

/** Writes compact XML the way the file writes its cells. */
export function formatCell(compact, style) {
  const parts = tokens(compact).map((part) => (part.tag && /^<[A-Za-z]/.test(part.text) ? { ...part, text: reorderAttributes(part.text) } : part));
  const closeTag = (tag) => (tag.endsWith("/>") ? tag.slice(0, tag.endsWith(" />") ? -3 : -2) + style.selfClose : tag);
  if (!style.pretty) return parts.map((p) => (p.tag ? closeTag(p.text) : p.text)).join("");
  const lines = [];
  let depth = 0;
  for (const part of parts) {
    if (!part.tag) {
      if (part.text.trim() !== "") lines.push(style.unit.repeat(depth) + part.text);
      continue;
    }
    if (part.text.startsWith("</")) depth = Math.max(0, depth - 1);
    lines.push(style.unit.repeat(depth) + closeTag(part.text));
    if (!part.text.startsWith("</") && !part.text.endsWith("/>") && !part.text.startsWith("<?")) depth++;
  }
  return lines.join(style.eol + style.indent);
}

/**
 * The edit that makes the page's text hold what the person changed, as `[start, end, text]` in
 * string indexes, or null when nothing differs.
 *
 * `change.xml` maps a cell's key to its compact XML, for the cells that were added or changed.
 * `change.removed` lists the keys of cells that are gone. `change.order` lists every cell of the
 * page in the order the editor keeps them, which is what a new cell is placed by. A cell of the
 * file that is in none of these is the agent's and stays where it is.
 */
export function cellEdit(text, page, change) {
  const graph = page.graph;
  const cells = graph.cells;
  const n = cells.length;
  const style = styleOf(text, graph);
  const gaps = gapsOf(text, graph);
  const index = new Map();
  cells.forEach((c, i) => index.set(c.key, i));
  const xml = change.xml || {};
  const isDirty = (key) => Object.hasOwn(xml, key);
  const removed = new Set((change.removed || []).filter((key) => !isDirty(key)));
  const order = (change.order || []).filter((key) => index.has(key) || isDirty(key));
  const inOrder = new Set(order);
  const textOnly = (key) => !inOrder.has(key) && !removed.has(key);

  const result = [];
  const placed = new Set();
  const push = (key) => {
    if (placed.has(key) || removed.has(key)) return;
    placed.add(key);
    result.push(key);
  };
  const keys = cells.map((c) => c.key);
  for (let j = 0; j < n && textOnly(keys[j]); j++) push(keys[j]);
  for (const key of order) {
    push(key);
    if (index.has(key)) {
      for (let j = index.get(key) + 1; j < n && textOnly(keys[j]) && !placed.has(keys[j]); j++) push(keys[j]);
    }
  }
  for (const key of keys) if (textOnly(key)) push(key);

  let l = 0;
  while (l < n && l < result.length && result[l] === keys[l] && !isDirty(keys[l])) l++;
  let r = 0;
  while (r < n - l && r < result.length - l && result[result.length - 1 - r] === keys[n - 1 - r] && !isDirty(keys[n - 1 - r])) r++;
  const region = result.slice(l, result.length - r);
  if (l === n - r && region.length === 0) return null;

  const start = l === 0 ? graph.root.openEnd : cells[l - 1].end;
  const end = n - r === n ? graph.root.closeStart : cells[n - r].start;
  let out = "";
  region.forEach((key, k) => {
    let gap;
    if (k === 0 && l < n) gap = gaps[l];
    else if (k > 0 && index.has(key) && index.has(region[k - 1]) && index.get(key) === index.get(region[k - 1]) + 1) gap = gaps[index.get(key)];
    else gap = style.sep;
    const body = isDirty(key) ? formatCell(xml[key], style) : text.slice(cells[index.get(key)].start, cells[index.get(key)].end);
    out += gap + body;
  });
  out += gaps[n - r];
  const old = text.slice(start, end);
  if (old === out) return null;
  // Whitespace both sides share stays out of the edit, so a changed cell is written over its own
  // bytes and nothing around it.
  let a = 0;
  while (a < old.length && a < out.length && old[a] === out[a] && /\s/.test(old[a])) a++;
  let b = 0;
  while (b < old.length - a && b < out.length - a && old[old.length - 1 - b] === out[out.length - 1 - b] && /\s/.test(old[old.length - 1 - b])) b++;
  return [start + a, end - b, out.slice(a, out.length - b)];
}

/** The edit for a compressed page: its whole content is written again. */
export function wholeEdit(text, page, content) {
  const el = page.element;
  if (el.selfClosing) {
    const tag = text.slice(el.start, el.end).replace(/\s*\/>$/, ">");
    return [el.start, el.end, `${tag}${content}</diagram>`];
  }
  if (text.slice(el.openEnd, el.closeStart) === content) return null;
  return [el.openEnd, el.closeStart, content];
}

export { XmlError };

const escapeAttr = (value) => String(value).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;");

/** A complete file for one page, uncompressed, written the way draw.io's desktop app writes it. */
export function newFile(graphXml, id, name) {
  const style = { eol: "\n", pretty: true, indent: "", unit: "  ", selfClose: " />" };
  const body = `<mxfile host="Margin"><diagram id="${escapeAttr(id)}" name="${escapeAttr(name)}">${graphXml}</diagram></mxfile>`;
  return formatCell(body, style) + "\n";
}

/**
 * The edit for a change to the list of pages: an added, removed, renamed or moved page. `spec` is
 * the pages as the editor has them, `{ id, name, content }`, `content` being the new page's body
 * (its graph model, or the compressed text for a file whose pages are compressed) and only needed
 * for a page the file does not have. The pages that are in the file keep their bytes.
 */
export function pagesEdit(text, doc, spec) {
  const top = doc.top;
  if (top.name !== "mxfile") return null;
  const diagrams = top.children.filter((c) => c.name === "diagram");
  const eol = text.includes("\r\n") ? "\r\n" : "\n";
  const first = diagrams[0];
  const lineStart = first ? text.lastIndexOf("\n", first.start) + 1 : 0;
  const indent = first && /^[ \t]*$/.test(text.slice(lineStart, first.start)) ? text.slice(lineStart, first.start) : "";
  const pretty = first ? text.slice(top.openEnd, first.start).includes("\n") : true;
  const sep = diagrams.length >= 2 ? text.slice(diagrams[0].end, diagrams[1].start) : pretty ? eol + indent : "";
  const unit = "  ";
  const style = { eol, pretty, indent, unit, selfClose: " />" };
  const unused = new Set(diagrams.map((_, i) => i));
  const parts = spec.map((page) => {
    const at = diagrams.findIndex((d, i) => unused.has(i) && (d.attrs.id ?? "") === page.id);
    if (at !== -1) {
      unused.delete(at);
      const el = diagrams[at];
      const original = text.slice(el.start, el.end);
      if ((el.attrs.name ?? "") === page.name) return original;
      const tag = text.slice(el.start, el.openEnd);
      const renamed = /\sname\s*=\s*("[^"]*"|'[^']*')/.test(tag)
        ? tag.replace(/(\sname\s*=\s*)("[^"]*"|'[^']*')/, (_, a) => `${a}"${escapeAttr(page.name)}"`)
        : tag.replace(/(\s*\/?>)$/, ` name="${escapeAttr(page.name)}"$1`);
      return renamed + original.slice(tag.length);
    }
    const open = `<diagram id="${escapeAttr(page.id)}" name="${escapeAttr(page.name)}">`;
    return formatCell(`${open}${page.content}</diagram>`, style);
  });
  if (!first) {
    const next = pretty ? eol + "  " + parts.join(sep) + eol : parts.join(sep);
    const old = text.slice(top.openEnd, top.closeStart);
    return old === next ? null : [top.openEnd, top.closeStart, next];
  }
  // Only the pages from the first that differs to the last that differs are written again.
  const originals = diagrams.map((d) => text.slice(d.start, d.end));
  const n = diagrams.length;
  let l = 0;
  while (l < n && l < parts.length && parts[l] === originals[l]) l++;
  let r = 0;
  while (r < n - l && r < parts.length - l && parts[parts.length - 1 - r] === originals[n - 1 - r]) r++;
  const fresh = parts.slice(l, parts.length - r);
  const gone = n - l - r;
  if (gone === 0 && fresh.length === 0) return null;
  if (gone === 0) {
    // Pages were added only.
    if (l < n) return [diagrams[l].start, diagrams[l].start, fresh.join(sep) + sep];
    return [diagrams[n - 1].end, diagrams[n - 1].end, sep + fresh.join(sep)];
  }
  const start = diagrams[l].start;
  const end = diagrams[l + gone - 1].end;
  if (fresh.length === 0) {
    // Pages were removed only, with the separator before them or, for the first, after them.
    if (l > 0) return [diagrams[l - 1].end, end, ""];
    return [start, r > 0 ? diagrams[n - r].start : end, ""];
  }
  return [start, end, fresh.join(sep)];
}
