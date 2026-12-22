// Finds a page's elements in its HTML source and works out the smallest source edit for a
// change made in the rendered page. Port of crates/margin/src/editors/html/source.rs.
//
// The Rust version reads byte positions from tree-sitter-html. This one has a small tolerant
// tokenizer and tree builder instead. Every offset that goes in or comes out is a UTF-8 byte
// offset of the source, because the core keeps text as UTF-8. Internally the parser works in
// UTF-16 indexes and converts through a prefix table.
//
// The rendered page is never serialized back: every edit replaces only the bytes of the one
// element it touches.
//
// Known differences from the Rust version (tree-sitter) are listed here:
// - A void element never holds text. Rust's tree puts the text after `<br>` inside it and
//   works around that; here the text is the parent's from the start, and the gaps are the same.
// - `/>` closes an element only for svg, math and their descendants, as in a browser.
//   tree-sitter honours it on every tag.
// - `</body>` and `</html>` close their element, so content after them lands outside it.
//   A browser would keep it in the body.
// - The tree builder knows the common implied end tags only (p, li, dt, dd, tr, td, th,
//   thead, tbody, tfoot, option, optgroup, head, headings). It is not a full HTML5 builder:
//   no foster parenting, no adoption agency for misnested formatting tags.
// - A stray end tag with no open element of that name is ignored.
// - A leading BOM does not count as page content in hasBodyContent.
// - title and textarea content is read as raw text (character references stay in the source)
//   and counts as text, so those elements stay editable. script and style do not.
// - A repeated attribute takes the last value, as in Rust (a browser keeps the first).

const VOID = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
  "wbr",
]);
const IMPLIED = new Set(["html", "head", "body", "tbody"]);
const RAW = new Set(["script", "style"]);
const ESCAPABLE_RAW = new Set(["textarea", "title"]);
const HEAD_OK = new Set(["title", "meta", "link", "base", "script", "style", "noscript", "template"]);
const P_CLOSERS = new Set([
  "address", "article", "aside", "blockquote", "details", "dialog", "div", "dl", "fieldset",
  "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header",
  "hgroup", "hr", "main", "menu", "nav", "ol", "p", "pre", "section", "table", "ul",
]);
const P_STOPS = new Set([
  "button", "object", "applet", "marquee", "template", "table", "td", "th", "caption", "html",
]);
const LIST_STOPS = new Set([
  "ul", "ol", "menu", "table", "td", "th", "caption", "button", "object", "applet", "marquee",
  "template", "html",
]);
const HEADINGS = new Set(["h1", "h2", "h3", "h4", "h5", "h6"]);

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

// --- Parsing -------------------------------------------------------------------------------

function isAsciiSpace(c) {
  return c === " " || c === "\t" || c === "\n" || c === "\r" || c === "\f";
}

function isAlpha(c) {
  return c !== undefined && /[A-Za-z]/.test(c);
}

function newElement(tag, start, startTagEnd) {
  return {
    tag,
    start,
    startTagEnd,
    end: startTagEnd,
    hasEndTag: false,
    endTagStart: null,
    id: null,
    classes: [],
    // Children: {kind: "element", el}, {kind: "text"|"raw"|"comment", start, end}.
    children: [],
  };
}

function buildTree(text) {
  const n = text.length;
  const root = newElement("#root", 0, 0);
  root.end = n;
  const stack = [root];
  let i = 0;
  let textStart = null;

  const top = () => stack[stack.length - 1];
  const flushText = (upTo) => {
    if (textStart !== null && upTo > textStart) {
      top().children.push({ kind: "text", start: textStart, end: upTo });
    }
    textStart = null;
  };
  const closeTo = (k, pos) => {
    while (stack.length > k) {
      const el = stack.pop();
      el.end = pos;
    }
  };
  const closeIfOpen = (names, stops, pos) => {
    for (let k = stack.length - 1; k >= 1; k--) {
      const el = stack[k];
      if (names.has(el.tag)) {
        closeTo(k, pos);
        return;
      }
      if (stops.has(el.tag)) return;
    }
  };
  const impliedClose = (tag, pos) => {
    if (top().tag === "head" && !HEAD_OK.has(tag)) closeTo(stack.length - 1, pos);
    if (P_CLOSERS.has(tag)) closeIfOpen(new Set(["p"]), P_STOPS, pos);
    if (HEADINGS.has(tag) && HEADINGS.has(top().tag)) closeTo(stack.length - 1, pos);
    switch (tag) {
      case "li":
        closeIfOpen(new Set(["li"]), LIST_STOPS, pos);
        break;
      case "dt":
      case "dd":
        closeIfOpen(new Set(["dt", "dd"]), LIST_STOPS, pos);
        break;
      case "tr":
        closeIfOpen(new Set(["tr"]), new Set(["table", "template"]), pos);
        break;
      case "td":
      case "th":
        closeIfOpen(new Set(["td", "th"]), new Set(["tr", "table", "template"]), pos);
        break;
      case "thead":
      case "tbody":
      case "tfoot":
        closeIfOpen(new Set(["thead", "tbody", "tfoot", "tr"]), new Set(["table", "template"]), pos);
        break;
      case "option":
        closeIfOpen(new Set(["option"]), new Set(["select", "datalist"]), pos);
        break;
      case "optgroup":
        closeIfOpen(new Set(["option", "optgroup"]), new Set(["select", "datalist"]), pos);
        break;
      default:
    }
  };

  while (i < n) {
    if (text[i] !== "<") {
      if (textStart === null) textStart = i;
      const next = text.indexOf("<", i);
      i = next < 0 ? n : next;
      continue;
    }
    const next = text[i + 1];
    if (text.startsWith("<!--", i)) {
      flushText(i);
      const close = text.indexOf("-->", i + 4);
      const stop = close < 0 ? n : close + 3;
      top().children.push({ kind: "comment", start: i, end: stop });
      i = stop;
    } else if (next === "!" || next === "?") {
      flushText(i);
      const close = text.indexOf(">", i);
      const stop = close < 0 ? n : close + 1;
      if (!/^<!doctype/i.test(text.slice(i, i + 9))) {
        top().children.push({ kind: "comment", start: i, end: stop });
      }
      i = stop;
    } else if (isAlpha(next)) {
      flushText(i);
      i = startTag(i);
    } else if (next === "/" && isAlpha(text[i + 2])) {
      flushText(i);
      i = endTag(i);
    } else {
      if (textStart === null) textStart = i;
      i += 1;
    }
  }
  flushText(n);
  closeTo(1, n);
  root.end = n;
  return root;

  function startTag(at) {
    let j = at + 1;
    while (j < n && !isAsciiSpace(text[j]) && text[j] !== "/" && text[j] !== ">") j++;
    const tag = text.slice(at + 1, j).toLowerCase();
    let id = null;
    let classes = [];
    let selfClosing = false;
    let closed = false;
    while (j < n) {
      while (j < n && (isAsciiSpace(text[j]) || text[j] === "/")) {
        selfClosing = text[j] === "/";
        j++;
      }
      if (j >= n) break;
      if (text[j] === ">") {
        j++;
        closed = true;
        break;
      }
      selfClosing = false;
      const nameStart = j;
      j++;
      while (j < n && !isAsciiSpace(text[j]) && text[j] !== "/" && text[j] !== ">" && text[j] !== "=") j++;
      const name = text.slice(nameStart, j).toLowerCase();
      let k = j;
      while (k < n && isAsciiSpace(text[k])) k++;
      let value = "";
      if (text[k] === "=") {
        k++;
        while (k < n && isAsciiSpace(text[k])) k++;
        const q = text[k];
        if (q === '"' || q === "'") {
          const close = text.indexOf(q, k + 1);
          const stop = close < 0 ? n : close;
          value = text.slice(k + 1, stop);
          j = close < 0 ? n : close + 1;
        } else {
          const vs = k;
          while (k < n && !isAsciiSpace(text[k]) && text[k] !== ">") k++;
          value = text.slice(vs, k);
          j = k;
        }
      }
      if (name === "id") id = value;
      else if (name === "class") classes = value.split(/[ \t\n\r\f]+/).filter(Boolean);
    }
    const tagEnd = closed ? j : n;
    impliedClose(tag, at);
    const el = newElement(tag, at, tagEnd);
    el.id = id;
    el.classes = classes;
    top().children.push({ kind: "element", el });
    const foreign = tag === "svg" || tag === "math" || stack.some((s) => s.tag === "svg" || s.tag === "math");
    if (VOID.has(tag) || (selfClosing && foreign)) {
      el.end = tagEnd;
      el.hasEndTag = false;
      return tagEnd;
    }
    if (RAW.has(tag) || ESCAPABLE_RAW.has(tag)) {
      const re = new RegExp(`</${tag}(?=[\\s/>]|$)`, "gi");
      re.lastIndex = tagEnd;
      const m = re.exec(text);
      const contentEnd = m ? m.index : n;
      if (contentEnd > tagEnd) {
        el.children.push({
          kind: RAW.has(tag) ? "raw" : "text",
          start: tagEnd,
          end: contentEnd,
        });
      }
      if (m) {
        const gt = text.indexOf(">", m.index);
        el.endTagStart = m.index;
        el.hasEndTag = true;
        el.end = gt < 0 ? n : gt + 1;
        return el.end;
      }
      el.end = n;
      return n;
    }
    stack.push(el);
    return tagEnd;
  }

  function endTag(at) {
    let j = at + 2;
    while (j < n && !isAsciiSpace(text[j]) && text[j] !== "/" && text[j] !== ">") j++;
    const tag = text.slice(at + 2, j).toLowerCase();
    const gt = text.indexOf(">", j);
    const stop = gt < 0 ? n : gt + 1;
    for (let k = stack.length - 1; k >= 1; k--) {
      if (stack[k].tag === tag) {
        const el = stack[k];
        closeTo(k + 1, at);
        stack.pop();
        el.endTagStart = at;
        el.hasEndTag = true;
        el.end = stop;
        return stop;
      }
    }
    return stop;
  }
}

// --- UTF-8 offsets -------------------------------------------------------------------------

function utf8Table(text) {
  const table = new Uint32Array(text.length + 1);
  let b = 0;
  let i = 0;
  while (i < text.length) {
    const cu = text.charCodeAt(i);
    table[i] = b;
    if (cu < 0x80) {
      b += 1;
      i += 1;
    } else if (cu < 0x800) {
      b += 2;
      i += 1;
    } else if (cu >= 0xd800 && cu < 0xdc00 && i + 1 < text.length) {
      const lo = text.charCodeAt(i + 1);
      if (lo >= 0xdc00 && lo < 0xe000) {
        b += 4;
        table[i + 1] = b;
        i += 2;
      } else {
        b += 3;
        i += 1;
      }
    } else {
      b += 3;
      i += 1;
    }
  }
  table[text.length] = b;
  return table;
}

function utf8Len(cp) {
  if (cp < 0x80) return 1;
  if (cp < 0x800) return 2;
  if (cp < 0x10000) return 3;
  return 4;
}

// --- Source access -------------------------------------------------------------------------

const RUST_BLANK = new RegExp("^[\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000]*$");

class HtmlSource {
  constructor(text) {
    this.text = text;
    this.root = buildTree(text);
    this.table = utf8Table(text);
  }

  /** The element at `path` (steps `[tag, nth]`, nth 1-based), or null. */
  find(path) {
    let node = this.root;
    let lastFound = false;
    for (const [tag, nth] of path) {
      const child = nthChild(node, tag, nth);
      if (child) {
        node = child;
        lastFound = true;
      } else if (IMPLIED.has(tag)) {
        lastFound = false;
      } else {
        return null;
      }
    }
    return lastFound ? this.#element(node) : null;
  }

  /** The path of the element whose bytes are exactly `range` ([start, end]), or null. */
  pathOf(range) {
    const [start, end] = range;
    const found = this.#search(this.root, [], start, end);
    return found;
  }

  #search(node, trail, start, end) {
    let nth = {};
    for (const child of node.children) {
      if (child.kind !== "element") continue;
      const el = child.el;
      nth[el.tag] = (nth[el.tag] ?? 0) + 1;
      const here = [...trail, [el.tag, nth[el.tag]]];
      const deeper = this.#search(el, here, start, end);
      if (deeper) return deeper;
      if (this.table[el.start] === start && this.table[el.end] === end) return here;
    }
    return null;
  }

  #element(node) {
    const t = this.table;
    const children = node.children;
    const textOnly = children.every((c) => c.kind === "text");
    const contentStart = node.startTagEnd;
    const contentEnd = Math.max(node.hasEndTag ? node.endTagStart : node.end, contentStart);
    const gaps = [];
    let at = contentStart;
    for (const c of children) {
      if (c.kind === "text") continue;
      const s = c.kind === "element" ? c.el.start : c.start;
      const e = c.kind === "element" ? c.el.end : c.end;
      gaps.push([at, Math.max(s, at)]);
      at = Math.max(e, at);
    }
    gaps.push([at, Math.max(contentEnd, at)]);
    const conv = ([s, e]) => [t[s], t[e]];
    const element = {
      range: conv([node.start, node.end]),
      content: conv([contentStart, contentEnd]),
      textOnly,
      gaps: gaps.map(conv),
      tag: node.tag,
      id: node.id,
      classes: [...node.classes],
      matches(page) {
        return matches(element, page);
      },
    };
    return element;
  }

  /** Whether the page shows anything: an element or text in its body (written or implied). */
  hasBodyContent() {
    return this.#shows(this.root);
  }

  #shows(node) {
    for (const c of node.children) {
      if (c.kind === "text") {
        const s = this.text.slice(c.start, c.end).replaceAll("﻿", "");
        if (!RUST_BLANK.test(s)) return true;
      } else if (c.kind === "element") {
        const tag = c.el.tag;
        if (tag === "html" || tag === "body") {
          if (this.#shows(c.el)) return true;
        } else if (!["head", "title", "meta", "link", "base"].includes(tag)) {
          return true;
        }
      }
    }
    return false;
  }
}

function nthChild(parent, tag, nth) {
  let seen = 0;
  for (const c of parent.children) {
    if (c.kind === "element" && c.el.tag === tag.toLowerCase()) {
      seen += 1;
      if (seen === nth) return c.el;
    }
  }
  return null;
}

/**
 * Whether the page's element can be this one: the same tag and id, and every class the source
 * gives it. `page` is `{tag, id, class}`.
 */
export function matches(element, page) {
  const pageClasses = (page.class ?? "").split(/[ \t\n\r\f]+/).filter(Boolean);
  return (
    element.tag.toLowerCase() === (page.tag ?? "").toLowerCase() &&
    (element.id ?? "") === (page.id ?? "") &&
    element.classes.every((c) => pageClasses.includes(c))
  );
}

/** Parses `text`. Returns an object with `find`, `pathOf` and `hasBodyContent`, or null. */
export function parse(text) {
  if (typeof text !== "string") return null;
  return new HtmlSource(text);
}

// --- Edits ---------------------------------------------------------------------------------

/**
 * The edit that turns an element's text `old` into `neu`, as `[start, end, replacement]` in
 * byte offsets, or null when nothing changed. Throws an Error with a reason when the source
 * does not read as `old`.
 */
export function textEdit(text, element, old, neu) {
  if (!element.textOnly) {
    throw new Error("only an element that holds just text can be edited in place");
  }
  return textEditIn(text, element.content, old, neu);
}

/** The edit for a run of text in gap `gap` of `element`. */
export function gapEdit(text, element, gap, old, neu) {
  const range = Number.isInteger(gap) ? element.gaps[gap] : undefined;
  if (!range) {
    throw new Error("the page has text where the source has none, perhaps from a script");
  }
  return textEditIn(text, range, old, neu);
}

function textEditIn(text, range, old, neu) {
  const bytes = encoder.encode(text);
  const [from, to] = range;
  const boundary = (p) => p === bytes.length || (p >= 0 && p < bytes.length && (bytes[p] & 0xc0) !== 0x80);
  if (from > to || to > bytes.length || !boundary(from) || !boundary(to)) {
    throw new Error("the element is outside the document");
  }
  const content = decoder.decode(bytes.slice(from, to));
  const visible = visibleChars(content);
  const shown = visible.map((v) => v.c);
  const oldChars = collapse(old);
  if (shown.length !== oldChars.length || shown.some((c, k) => c !== oldChars[k])) {
    throw new Error("the page shows other text than the source has, perhaps from a script");
  }
  const newChars = collapse(neu);
  let prefix = 0;
  while (prefix < oldChars.length && prefix < newChars.length && oldChars[prefix] === newChars[prefix]) prefix++;
  const maxSuffix = Math.min(oldChars.length, newChars.length) - prefix;
  let suffix = 0;
  while (
    suffix < maxSuffix &&
    oldChars[oldChars.length - 1 - suffix] === newChars[newChars.length - 1 - suffix]
  ) {
    suffix++;
  }
  if (prefix === oldChars.length && prefix === newChars.length) return null;
  const startOf = (i) => {
    if (i < visible.length) return from + visible[i].s;
    if (visible.length > 0) return from + visible[visible.length - 1].e;
    return from + leadingSpace(content);
  };
  const start = startOf(prefix);
  const end = startOf(oldChars.length - suffix);
  const middle = newChars.slice(prefix, newChars.length - suffix).join("");
  return [start, Math.max(end, start), escapeHtml(middle)];
}

/**
 * The byte range to remove to delete `element`: the whole lines when the element is alone on
 * them, else just the element. Returns `[start, end]`.
 */
export function deleteRange(text, element) {
  const bytes = encoder.encode(text);
  const [start, end] = element.range;
  let lineStart = start;
  while (lineStart > 0 && bytes[lineStart - 1] !== 0x0a) lineStart--;
  const before = decoder.decode(bytes.slice(lineStart, start));
  let lineEnd = bytes.length;
  for (let k = end; k < bytes.length; k++) {
    if (bytes[k] === 0x0a) {
      lineEnd = k + 1;
      break;
    }
  }
  const after = decoder.decode(bytes.slice(end, lineEnd));
  if (RUST_BLANK.test(before) && RUST_BLANK.test(after)) return [lineStart, lineEnd];
  return [start, end];
}

/** Splices `[start, end, replacement]` (byte offsets) into `text`. */
export function applyEdit(text, [start, end, replacement]) {
  const bytes = encoder.encode(text);
  return (
    decoder.decode(bytes.slice(0, start)) + replacement + decoder.decode(bytes.slice(end))
  );
}

// --- Visible text --------------------------------------------------------------------------

/** Text as a browser shows it, each character with the byte range (in `content`) it stands for. */
function visibleChars(content) {
  const out = [];
  let i = 0;
  let b = 0;
  while (i < content.length) {
    const cp = content.codePointAt(i);
    const c = String.fromCodePoint(cp);
    if (isAsciiSpace(c)) {
      let j = i;
      while (j < content.length && isAsciiSpace(content[j])) j++;
      const run = j - i;
      const last = out[out.length - 1];
      if (last && last.c === " " && last.e === b) last.e = b + run;
      else out.push({ c: " ", s: b, e: b + run });
      i += run;
      b += run;
      continue;
    }
    if (c === "&") {
      const decoded = decodeEntity(content.slice(i));
      if (decoded) {
        out.push({ c: decoded[0], s: b, e: b + decoded[1] });
        i += decoded[1];
        b += decoded[1];
        continue;
      }
    }
    out.push({ c, s: b, e: b + utf8Len(cp) });
    i += c.length;
    b += utf8Len(cp);
  }
  if (out.length > 0 && out[0].c === " ") out.shift();
  if (out.length > 0 && out[out.length - 1].c === " ") out.pop();
  return out;
}

function leadingSpace(content) {
  let k = 0;
  while (k < content.length && isAsciiSpace(content[k])) k++;
  return k;
}

function collapse(text) {
  const out = [];
  for (const c of text) {
    if (isAsciiSpace(c)) {
      if (out[out.length - 1] !== " ") out.push(" ");
    } else {
      out.push(c);
    }
  }
  if (out[0] === " ") out.shift();
  if (out[out.length - 1] === " ") out.pop();
  return out;
}

const LATIN1 = [
  "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
  "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
  "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
  "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
  "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
  "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
  "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
  "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
  "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
  "uuml", "yacute", "thorn", "yuml",
];

const NAMED = new Map([
  ["amp", "&"], ["lt", "<"], ["gt", ">"], ["quot", '"'], ["apos", "'"],
  ["ndash", "–"], ["mdash", "—"], ["lsquo", "‘"], ["rsquo", "’"],
  ["sbquo", "‚"], ["ldquo", "“"], ["rdquo", "”"], ["bdquo", "„"],
  ["dagger", "†"], ["Dagger", "‡"], ["bull", "•"], ["hellip", "…"],
  ["permil", "‰"], ["prime", "′"], ["lsaquo", "‹"], ["rsaquo", "›"],
  ["euro", "€"], ["trade", "™"], ["larr", "←"], ["uarr", "↑"],
  ["rarr", "→"], ["darr", "↓"], ["harr", "↔"], ["minus", "−"],
  ["le", "≤"], ["ge", "≥"], ["ne", "≠"],
]);

/**
 * A character reference at the start of `text`: `[char, lengthInBytes]`, or null. An unknown
 * name is not decoded.
 */
export function decodeEntity(text) {
  // Look only at the first 34 characters for the `;`.
  let end = -1;
  let idx = 0;
  let count = 0;
  for (const ch of text) {
    if (count >= 34) break;
    if (ch === ";") {
      end = idx;
      break;
    }
    idx += ch.length;
    count++;
  }
  if (end < 0) return null;
  const name = text.slice(1, end);
  let c;
  if (name.startsWith("#")) {
    const num = name.slice(1);
    let code;
    if (/^[xX]/.test(num)) {
      const hex = num.slice(1);
      if (!/^\+?[0-9a-fA-F]+$/.test(hex)) return null;
      code = parseInt(hex, 16);
    } else {
      if (!/^\+?[0-9]+$/.test(num)) return null;
      code = parseInt(num, 10);
    }
    if (!(code <= 0x10ffff) || (code >= 0xd800 && code < 0xe000)) return null;
    c = String.fromCodePoint(code);
  } else if (LATIN1.includes(name)) {
    c = String.fromCodePoint(0xa0 + LATIN1.indexOf(name));
  } else if (NAMED.has(name)) {
    c = NAMED.get(name);
  } else {
    return null;
  }
  return [c, end + 1];
}

function escapeHtml(text) {
  let out = "";
  for (const c of text) {
    if (c === "&") out += "&amp;";
    else if (c === "<") out += "&lt;";
    else if (c === ">") out += "&gt;";
    else if (c === " ") out += "&nbsp;";
    else out += c;
  }
  return out;
}
