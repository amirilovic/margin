// A small tolerant XML scanner. It records where every element sits in the text, as character
// indexes, so a change to one cell can be written back as one range. No DOM, so it runs under node.

export class XmlError extends Error {
  constructor(message, line) {
    super(message);
    this.line = line;
  }
}

export function lineOf(text, index) {
  let line = 1;
  for (let i = text.indexOf("\n"); i !== -1 && i < index; i = text.indexOf("\n", i + 1)) line++;
  return line;
}

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };

export function decodeEntities(value) {
  return value.replace(/&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);/g, (whole, name) => {
    if (name[0] === "#") {
      const code = name[1] === "x" || name[1] === "X" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
      try {
        return String.fromCodePoint(code);
      } catch (error) {
        return whole;
      }
    }
    return Object.hasOwn(ENTITIES, name) ? ENTITIES[name] : whole;
  });
}

const NAME_START = /[A-Za-z_:À-￿]/;
const NAME_CHAR = /[A-Za-z0-9_:.\-·À-￿]/;
const SPACE = /[ \t\r\n]/;

/**
 * Scans `text` and returns the root element. An element is
 * `{ name, attrs, start, openEnd, closeStart, end, selfClosing, children }`: `start` to `openEnd`
 * is its start tag, `openEnd` to `closeStart` its content and `closeStart` to `end` its end tag.
 * Throws an XmlError with the line when the text is not well formed.
 */
export function scan(text) {
  const n = text.length;
  const fail = (message, at) => {
    throw new XmlError(message, lineOf(text, at));
  };
  const stack = [];
  let root = null;
  let i = text.charCodeAt(0) === 0xfeff ? 1 : 0;
  while (i < n) {
    const lt = text.indexOf("<", i);
    const chunk = text.slice(i, lt === -1 ? n : lt);
    if (stack.length === 0 && chunk.trim() !== "") {
      fail(root ? "text after the root element" : "text before the root element", i);
    }
    if (lt === -1) break;
    i = lt;
    if (text.startsWith("<!--", i)) {
      const end = text.indexOf("-->", i + 4);
      if (end === -1) fail("a comment is not closed", i);
      i = end + 3;
    } else if (text.startsWith("<![CDATA[", i)) {
      const end = text.indexOf("]]>", i + 9);
      if (end === -1) fail("a CDATA section is not closed", i);
      if (stack.length === 0) fail("a CDATA section outside the root element", i);
      i = end + 3;
    } else if (text.startsWith("<?", i)) {
      const end = text.indexOf("?>", i + 2);
      if (end === -1) fail("a processing instruction is not closed", i);
      i = end + 2;
    } else if (text.startsWith("<!", i)) {
      let depth = 0;
      let j = i + 2;
      for (; j < n; j++) {
        if (text[j] === "[") depth++;
        else if (text[j] === "]") depth--;
        else if (text[j] === ">" && depth <= 0) break;
      }
      if (j >= n) fail("a declaration is not closed", i);
      i = j + 1;
    } else if (text[i + 1] === "/") {
      const end = text.indexOf(">", i);
      if (end === -1) fail("an end tag is not closed", i);
      const name = text.slice(i + 2, end).trim();
      const top = stack.pop();
      if (!top) fail(`</${name}> has no start tag`, i);
      if (top.name !== name) fail(`</${name}> does not match <${top.name}>`, i);
      top.closeStart = i;
      top.end = end + 1;
      i = end + 1;
    } else {
      const element = { name: "", attrs: {}, start: i, openEnd: 0, closeStart: 0, end: 0, selfClosing: false, children: [] };
      let j = i + 1;
      if (!NAME_START.test(text[j] || "")) fail("a tag has no name", i);
      while (j < n && NAME_CHAR.test(text[j])) j++;
      element.name = text.slice(i + 1, j);
      for (;;) {
        while (j < n && SPACE.test(text[j])) j++;
        if (j >= n) fail(`<${element.name}> is not closed`, i);
        if (text[j] === ">") {
          j++;
          break;
        }
        if (text[j] === "/" && text[j + 1] === ">") {
          element.selfClosing = true;
          j += 2;
          break;
        }
        const nameStart = j;
        while (j < n && NAME_CHAR.test(text[j])) j++;
        if (j === nameStart) fail(`<${element.name}> has an unexpected character "${text[j]}"`, j);
        const attr = text.slice(nameStart, j);
        while (j < n && SPACE.test(text[j])) j++;
        if (text[j] !== "=") fail(`the attribute ${attr} of <${element.name}> has no value`, j);
        j++;
        while (j < n && SPACE.test(text[j])) j++;
        const quote = text[j];
        if (quote !== '"' && quote !== "'") fail(`the attribute ${attr} of <${element.name}> is not quoted`, j);
        const close = text.indexOf(quote, j + 1);
        if (close === -1) fail(`the attribute ${attr} of <${element.name}> is not closed`, j);
        const value = text.slice(j + 1, close);
        if (value.includes("<")) fail(`the attribute ${attr} of <${element.name}> holds a "<"`, j);
        if (Object.hasOwn(element.attrs, attr)) fail(`<${element.name}> has the attribute ${attr} twice`, j);
        element.attrs[attr] = decodeEntities(value);
        j = close + 1;
      }
      element.openEnd = j;
      const parent = stack[stack.length - 1];
      if (parent) parent.children.push(element);
      else if (root) fail("a second root element", i);
      else root = element;
      if (element.selfClosing) {
        element.closeStart = j;
        element.end = j;
      } else {
        stack.push(element);
      }
      i = j;
    }
  }
  if (stack.length) fail(`<${stack[stack.length - 1].name}> is not closed`, stack[stack.length - 1].start);
  if (!root) fail("there is no element in the file", 0);
  return root;
}

/** Splits compact XML into its tags and the text between them. */
export function tokens(xml) {
  const out = [];
  let i = 0;
  while (i < xml.length) {
    if (xml[i] !== "<") {
      const next = xml.indexOf("<", i);
      const end = next === -1 ? xml.length : next;
      out.push({ text: xml.slice(i, end), tag: false });
      i = end;
      continue;
    }
    let j = i + 1;
    let quote = "";
    for (; j < xml.length; j++) {
      const c = xml[j];
      if (quote) {
        if (c === quote) quote = "";
      } else if (c === '"' || c === "'") quote = c;
      else if (c === ">") break;
    }
    out.push({ text: xml.slice(i, j + 1), tag: true });
    i = j + 1;
  }
  return out;
}
