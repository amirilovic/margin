// A JSON scanner that keeps byte offsets. The text of a .excalidraw file is the document, and an
// edit must touch only the bytes of the element that changed, so the page needs to know where
// every element starts and ends. The scanner validates the whole text and records children only
// for the top-level fields, the items of arrays at depth 1 and the fields of objects at depth 1.
// Everything deeper is checked and skipped.
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
const encoder = new TextEncoder();

export const decode = (bytes) => decoder.decode(bytes);
export const encode = (text) => encoder.encode(text);

export class ScanError extends Error {
  constructor(message, offset) {
    super(message);
    this.offset = offset;
  }
}

const SPACE = new Set([0x20, 0x0a, 0x0d, 0x09]);
const NUMBER = /^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/;

/** Scans `bytes` and returns the root node. Throws a ScanError for a syntax error. */
export function scan(bytes) {
  const n = bytes.length;
  let i = 0;

  const fail = (message, at = i) => {
    throw new ScanError(message, at);
  };
  const describe = () => {
    if (i >= n) return "the end of the text";
    const c = bytes[i];
    if (c < 0x20) return "a control character";
    if (c >= 0x80) return "a character that is not JSON";
    return `"${String.fromCharCode(c)}"`;
  };
  const ws = () => {
    while (i < n && SPACE.has(bytes[i])) i++;
  };

  function string() {
    const start = i;
    i++;
    for (;;) {
      if (i >= n) fail("The string is not closed", start);
      const c = bytes[i];
      if (c === 0x22) {
        i++;
        return { type: "string", start, end: i };
      }
      if (c < 0x20) fail("A string holds a line break or control character");
      if (c === 0x5c) {
        const e = bytes[i + 1];
        if (e === 0x75) {
          for (let k = 2; k < 6; k++) {
            const h = bytes[i + k];
            const hex = (h >= 0x30 && h <= 0x39) || (h >= 0x41 && h <= 0x46) || (h >= 0x61 && h <= 0x66);
            if (!hex) fail("A \\u escape needs four hex digits", i + k);
          }
          i += 6;
        } else if (e !== undefined && '"\\/bfnrt'.includes(String.fromCharCode(e))) {
          i += 2;
        } else {
          fail("Unknown escape in a string", i + 1);
        }
      } else {
        i++;
      }
    }
  }

  function number() {
    const start = i;
    while (i < n && bytes[i] !== 0x2c && bytes[i] !== 0x5d && bytes[i] !== 0x7d && !SPACE.has(bytes[i])) i++;
    if (!NUMBER.test(decode(bytes.subarray(start, i)))) fail("This is not a valid number", start);
    return { type: "number", start, end: i };
  }

  function literal(word) {
    const start = i;
    for (let k = 0; k < word.length; k++) {
      if (bytes[i + k] !== word.charCodeAt(k)) fail(`Unexpected ${describe()}`, i + k);
    }
    i += word.length;
    return { type: "literal", start, end: i };
  }

  function object(depth) {
    const start = i;
    const fields = [];
    i++;
    ws();
    if (bytes[i] === 0x7d) {
      i++;
      return { type: "object", start, end: i, fields };
    }
    for (;;) {
      ws();
      if (bytes[i] !== 0x22) fail(`Expected a property name in quotes but found ${describe()}`);
      const key = string();
      ws();
      if (bytes[i] !== 0x3a) fail(`Expected ":" after a property name but found ${describe()}`);
      i++;
      ws();
      const node = value(depth + 1);
      if (depth <= 1) fields.push({ key: JSON.parse(decode(bytes.subarray(key.start, key.end))), keyStart: key.start, node });
      ws();
      if (bytes[i] === 0x2c) {
        i++;
        continue;
      }
      if (bytes[i] === 0x7d) {
        i++;
        return { type: "object", start, end: i, fields };
      }
      fail(`Expected "," or "}" but found ${describe()}`);
    }
  }

  function array(depth) {
    const start = i;
    const items = [];
    i++;
    ws();
    if (bytes[i] === 0x5d) {
      i++;
      return { type: "array", start, end: i, items };
    }
    for (;;) {
      ws();
      const node = value(depth + 1);
      if (depth <= 1) items.push(node);
      ws();
      if (bytes[i] === 0x2c) {
        i++;
        continue;
      }
      if (bytes[i] === 0x5d) {
        i++;
        return { type: "array", start, end: i, items };
      }
      fail(`Expected "," or "]" but found ${describe()}`);
    }
  }

  function value(depth) {
    if (i >= n) fail("The text ends where a value is expected");
    const c = bytes[i];
    if (c === 0x7b) return object(depth);
    if (c === 0x5b) return array(depth);
    if (c === 0x22) return string();
    if (c === 0x2d || (c >= 0x30 && c <= 0x39)) return number();
    if (c === 0x74) return literal("true");
    if (c === 0x66) return literal("false");
    if (c === 0x6e) return literal("null");
    return fail(`Unexpected ${describe()}`);
  }

  ws();
  const root = value(0);
  ws();
  if (i < n) fail(`Unexpected ${describe()} after the end of the JSON`);
  return root;
}

/** The 1-based line and column (in characters) of a byte offset. */
export function position(bytes, offset) {
  const before = decode(bytes.subarray(0, Math.min(offset, bytes.length)));
  const lines = before.split("\n");
  return { line: lines.length, column: [...lines[lines.length - 1]].length + 1 };
}
