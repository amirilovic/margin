// What the page knows about the drawing and how it turns what the person does into what it sends
// Margin. No DOM here, so it runs under node in the tests.
//
// The text is the document and Margin holds it. Margin sends every change to it after the fact
// (`changed`), and this page only asks for changes with `replace`, naming the version of the text
// it computed them from. A hand edit becomes one `replace` that touches only the bytes of the
// elements that changed. The model keeps `synced`, the version of every element as the text has
// it, and compares the live scene with that to find what to send.
import { ScanError, decode, encode, position, scan } from "./scan.js";

export const SOURCE = "margin";
const MAX_REBASES = 3;

// Which element types write `lastCommittedPoint: null`, as Excalidraw's own save does
// (`clearElementsForExport` in excalidraw's data/index.ts).
const LINEAR = new Set(["line", "arrow"]);

// The appState a new file gets: what `cleanAppStateForExport` keeps in Excalidraw 0.18.1. The
// page replaces it with the real one.
export const DEFAULT_APP_STATE = { gridSize: 20, gridStep: 5, gridModeEnabled: false, viewBackgroundColor: "#ffffff" };

// Copied from extensions/html/source.js (applyEdit), on bytes: splices `[start, end, replacement]`
// (byte offsets) into `bytes`.
export function applyEditBytes(bytes, [start, end, replacement]) {
  const middle = encode(replacement);
  const out = new Uint8Array(start + middle.length + (bytes.length - end));
  out.set(bytes.subarray(0, start), 0);
  out.set(middle, start);
  out.set(bytes.subarray(end), start + middle.length);
  return out;
}

export function byteLength(text) {
  return encode(text).length;
}

// --- Parsing ------------------------------------------------------------------------------

function isBlank(bytes) {
  for (const b of bytes) if (b !== 0x20 && b !== 0x0a && b !== 0x0d && b !== 0x09) return false;
  return true;
}

function failure(bytes, offset, message) {
  const { line, column } = position(bytes, offset);
  return { kind: "error", error: { message, line, column } };
}

/**
 * Parses the bytes of a .excalidraw file. Returns `{ kind: "empty" }`, `{ kind: "error", error }`
 * with the message, line and column, or `{ kind: "ok", ... }` with the byte range of every element
 * and the file's layout (line end, indent unit).
 */
export function parse(bytes) {
  if (isBlank(bytes)) return { kind: "empty", bytes };
  let root;
  try {
    root = scan(bytes);
  } catch (error) {
    if (error instanceof ScanError) return failure(bytes, error.offset, error.message);
    throw error;
  }
  if (root.type !== "object") return failure(bytes, root.start, "This is not an Excalidraw drawing: the text is not a JSON object");
  const field = (name) => root.fields.find((f) => f.key === name);
  const type = field("type");
  const typeValue = type && type.node.type === "string" ? JSON.parse(decode(bytes.subarray(type.node.start, type.node.end))) : null;
  if (typeValue !== "excalidraw") {
    const at = type ? type.node.start : root.start;
    const found = typeValue === null ? "has no type" : `has the type "${typeValue}"`;
    return failure(bytes, at, `This is not an Excalidraw drawing: the file ${found}, and Excalidraw files have the type "excalidraw"`);
  }
  const elements = field("elements");
  if (!elements || elements.node.type !== "array") {
    return failure(bytes, elements ? elements.node.start : root.start, 'This is not an Excalidraw drawing: it has no "elements" list');
  }
  const items = [];
  for (const [index, node] of elements.node.items.entries()) {
    if (node.type !== "object") return failure(bytes, node.start, "This is not an Excalidraw drawing: an element is not an object");
    const raw = decode(bytes.subarray(node.start, node.end));
    const value = JSON.parse(raw);
    items.push({
      raw,
      index,
      start: node.start,
      end: node.end,
      id: typeof value.id === "string" ? value.id : null,
      version: value.version,
      versionNonce: value.versionNonce,
      isDeleted: value.isDeleted === true,
      value,
    });
  }
  const files = field("files");
  const layout = layoutOf(bytes, root, elements.node, items);
  return {
    kind: "ok",
    bytes,
    root,
    fields: root.fields,
    elementsNode: elements.node,
    items,
    byId: new Map(items.filter((it) => it.id !== null).map((it) => [it.id, it])),
    filesNode: files && files.node.type === "object" ? files.node : null,
    ...layout,
  };
}

function layoutOf(bytes, root, arrayNode, items) {
  const eol = bytes.includes(0x0d) && decode(bytes.subarray(0, Math.min(bytes.length, 1 << 16))).includes("\r\n") ? "\r\n" : "\n";
  // The indent unit: the white space after the first line break inside the root object.
  let unit = null;
  const first = root.fields[0];
  if (first) {
    const gap = decode(bytes.subarray(root.start + 1, first.keyStart));
    const nl = gap.lastIndexOf("\n");
    if (nl >= 0) unit = gap.slice(nl + 1);
  }
  const pretty = unit !== null;
  let elemIndent = pretty ? unit + unit : "";
  let arrayPretty = pretty;
  if (items.length) {
    const gap = decode(bytes.subarray(arrayNode.start + 1, items[0].start));
    const nl = gap.lastIndexOf("\n");
    arrayPretty = nl >= 0;
    elemIndent = arrayPretty ? gap.slice(nl + 1) : "";
  }
  let sep;
  if (items.length > 1) sep = decode(bytes.subarray(items[0].end, items[1].start));
  else sep = arrayPretty ? "," + eol + elemIndent : ",";
  return { eol, unit, pretty, arrayPretty, elemIndent, sep };
}

// --- Writing ------------------------------------------------------------------------------

function cleanElement(element) {
  if (LINEAR.has(element.type) && "lastCommittedPoint" in element) return { ...element, lastCommittedPoint: null };
  return element;
}

// JSON for `value`, in the file's style: indented by `unit` with `prefix` in front of every line
// after the first, or compact when the file is.
function jsonIn(value, p, prefix) {
  if (!p.pretty) return JSON.stringify(value);
  const lines = JSON.stringify(value, null, p.unit).split("\n");
  return lines.map((line, k) => (k === 0 ? line : prefix + line)).join(p.eol);
}

function elementJson(element, p) {
  return jsonIn(cleanElement(element), p, p.arrayPretty ? p.elemIndent : "");
}

/** The whole text of a new file, as Excalidraw's own save writes it. */
export function newFileText(elements, files, appState = DEFAULT_APP_STATE) {
  const live = elements.filter((e) => !e.isDeleted).map(cleanElement);
  return JSON.stringify({ type: "excalidraw", version: 2, source: SOURCE, elements: live, appState, files }, null, 2);
}

// --- The model ----------------------------------------------------------------------------

const versionOf = (e) => ({ version: e.version, versionNonce: e.versionNonce });
const sameVersion = (a, b) => !!a && !!b && a.version === b.version && a.versionNonce === b.versionNonce;

export class Model {
  /** `restore` repairs a list of elements read from the text (Excalidraw's `restoreElements`). */
  constructor({ restore = (elements) => elements, appState = () => DEFAULT_APP_STATE } = {}) {
    this.restore = restore;
    this.appState = appState;
    this.bytes = new Uint8Array(0);
    this.version = 0;
    this.parsed = { kind: "empty" };
    // id -> { version, versionNonce }: every element as the text has it.
    this.synced = new Map();
    // The ids of the visible elements, in the order the text has them.
    this.order = [];
    // The `replace` waiting for Margin's answer.
    this.inflight = null;
    this.rebases = 0;
    // The person is in the middle of a gesture; nothing is sent or applied until it ends.
    this.gesture = false;
    // The text changed during a gesture.
    this.held = false;
    // Excalidraw may repair what it was given (a missing index, a bound text) and bump the
    // version. The first scene after it was given elements takes those versions as the text's, so
    // that opening a file is never an edit. `"all"` or a set of ids.
    this.adopting = null;
  }

  get text() {
    return decode(this.bytes);
  }

  // Margin's `init`. Returns what the page should do.
  init(text, version) {
    this.bytes = encode(text);
    this.version = version;
    this.inflight = null;
    this.rebases = 0;
    this.held = false;
    this.parsed = parse(this.bytes);
    return this.load();
  }

  // Shows the text in the page as a new scene, or the reason it can not.
  load() {
    const p = this.parsed;
    this.synced = new Map();
    this.order = [];
    this.inflight = null;
    this.adopting = "all";
    if (p.kind === "error") return [{ kind: "error", error: p.error }];
    if (p.kind === "empty") return [{ kind: "load", elements: [], files: {}, appState: {} }];
    const elements = this.restore(p.items.map((it) => it.value));
    for (const element of elements) this.synced.set(element.id, versionOf(element));
    this.order = elements.filter((e) => !e.isDeleted).map((e) => e.id);
    return [{ kind: "load", elements, files: this.filesOf(p), appState: this.appStateOf(p) }];
  }

  // The file's own appState (the background colour, the grid), for the first view of it.
  appStateOf(p) {
    const field = p.fields.find((f) => f.key === "appState");
    if (!field || field.node.type !== "object") return {};
    try {
      return JSON.parse(decode(p.bytes.subarray(field.node.start, field.node.end)));
    } catch (error) {
      return {};
    }
  }

  filesOf(p) {
    if (!p.filesNode) return {};
    try {
      return JSON.parse(decode(p.bytes.subarray(p.filesNode.start, p.filesNode.end)));
    } catch (error) {
      return {};
    }
  }

  // Margin's `theme`: the page follows it and the file stays as it is.
  theme(theme) {
    return [{ kind: "theme", mode: theme && theme.mode === "dark" ? "dark" : "light", vars: (theme && theme.vars) || {} }];
  }

  // Margin's `changed`: the text changed, whoever changed it.
  changed(changes, version, scene) {
    const echo = this.isEcho(changes, version);
    for (const change of changes) this.bytes = applyEditBytes(this.bytes, [change.range[0], change.range[1], change.text]);
    this.version = version;
    const before = this.parsed;
    this.parsed = parse(this.bytes);
    if (echo) {
      this.rebases = 0;
      this.confirm(this.inflight);
      this.inflight = null;
      return this.sync(scene);
    }
    return this.incoming(before, scene);
  }

  // Margin refused a `replace`: this is the text as it is.
  rebase(text, version, scene) {
    const bytes = encode(text);
    const before = this.parsed;
    this.inflight = null;
    this.rebases += 1;
    this.bytes = bytes;
    this.version = version;
    this.parsed = parse(bytes);
    if (this.rebases > MAX_REBASES) {
      // The same edit was refused again and again. Show the text and drop what the person did.
      this.rebases = 0;
      return [
        { kind: "log", message: "Margin refused the same edit " + (MAX_REBASES + 1) + " times; the drawing was reloaded from the text" },
        { kind: "notice", message: "The last change was not applied because the file was changing. The drawing shows the file as it is." },
        ...this.load(),
      ];
    }
    return this.incoming(before, scene);
  }

  isEcho(changes, version) {
    const f = this.inflight;
    if (!f || changes.length !== 1 || version !== f.base + 1) return false;
    const [change] = changes;
    return change.range[0] === f.range[0] && change.range[1] === f.range[1] && change.text === f.text;
  }

  // The text now has what was sent.
  confirm(flight) {
    for (const [id, state] of flight.sent) this.synced.set(id, state);
    this.order = flight.order;
  }

  // The text changed in a way the page did not ask for: bring the scene in line.
  incoming(before, scene) {
    const p = this.parsed;
    if (p.kind !== "ok") {
      this.held = false;
      return this.load();
    }
    if (before.kind !== "ok") return this.load();
    if (this.gesture) {
      // Keep the text the scene was last in line with, over any number of held changes.
      if (!this.held) this.heldBase = before;
      this.held = true;
      return [];
    }
    const [effects, now] = this.reconcile(scene, before);
    return [...effects, ...this.sync(now)];
  }

  // Margin's text and the scene differ. For each element: the person's unsent change wins, and
  // otherwise the text's version does.
  reconcile(scene, before) {
    const p = this.parsed;
    // An edit of the text need not bump the element's version (the agent does not), so what the
    // text says is compared with what it said before.
    const old = before && before.kind === "ok" ? before.byId : new Map();
    const textChanged = (item) => !old.has(item.id) || old.get(item.id).raw !== item.raw;
    const live = new Map(scene.elements.map((e) => [e.id, e]));
    const next = [];
    const taken = new Set();
    const textIds = new Set();
    let changed = false;
    const fromText = [];
    for (const item of p.items) {
      if (item.id === null) continue;
      const l = live.get(item.id);
      const prev = this.synced.get(item.id);
      const dirty = !!l && !sameVersion(l, prev);
      if (l && (dirty || (sameVersion(l, item) && !textChanged(item)))) continue;
      fromText.push(item);
    }
    const restored = new Map(this.restore(fromText.map((it) => it.value)).map((e) => [e.id, e]));
    for (const item of p.items) {
      if (item.id === null || taken.has(item.id)) continue;
      taken.add(item.id);
      const l = live.get(item.id);
      const prev = this.synced.get(item.id);
      let chosen;
      if (l && !sameVersion(l, prev)) {
        chosen = l;
      } else if (restored.has(item.id)) {
        chosen = restored.get(item.id);
        // The scene should see a new version, even when the text has the old one.
        if (l && sameVersion(l, chosen)) chosen = { ...chosen, version: l.version + 1, versionNonce: Math.floor(Math.random() * 2 ** 31) };
        this.synced.set(item.id, versionOf(chosen));
        textIds.add(item.id);
        changed = true;
      } else {
        chosen = l;
        if (l) this.synced.set(item.id, versionOf(l));
      }
      if (chosen) next.push(chosen);
    }
    for (const [id, l] of live) {
      if (taken.has(id)) continue;
      const prev = this.synced.get(id);
      if (prev && prev.gone && sameVersion(l, prev)) {
        // Deleted by the person and already out of the text.
        next.push(l);
      } else if (prev && sameVersion(l, prev)) {
        // The text dropped an element the person did not touch.
        this.synced.delete(id);
        changed = true;
      } else {
        // The person's own element, not in the text yet (or one they deleted; both go on).
        this.synced.delete(id);
        next.push(l);
      }
    }
    this.order = next.filter((e) => !e.isDeleted).map((e) => e.id);
    const effects = [];
    const known = new Set(Object.keys(scene.files || {}));
    if (p.filesNode && p.filesNode.fields.some((f) => !known.has(f.key))) {
      const missing = Object.values(this.filesOf(p)).filter((f) => f && !known.has(f.id));
      if (missing.length) effects.push({ kind: "files", files: missing });
    }
    if (changed) {
      effects.push({ kind: "scene", elements: next });
      if (this.adopting !== "all") this.adopting = new Set([...(this.adopting || []), ...textIds]);
    }
    // The scene as it is once the page has applied the effects.
    return [effects, changed ? { ...scene, elements: next } : scene];
  }

  // The page's scene or gesture changed. `gesture` is true while the person is drawing, dragging,
  // resizing or typing.
  update(scene, gesture) {
    this.gesture = !!gesture;
    if (this.gesture) return [];
    this.adopt(scene);
    const effects = [];
    if (this.held) {
      this.held = false;
      if (this.parsed.kind === "ok") {
        const [more, now] = this.reconcile(scene, this.heldBase);
        effects.push(...more);
        scene = now;
      }
    }
    return [...effects, ...this.sync(scene)];
  }

  adopt(scene) {
    const which = this.adopting;
    if (!which) return;
    this.adopting = null;
    for (const e of scene.elements) {
      const prev = this.synced.get(e.id);
      if (prev && !prev.gone && (which === "all" || which.has(e.id))) this.synced.set(e.id, versionOf(e));
    }
  }

  // What the person changed, as one `replace`. Nothing while another is waiting for its answer,
  // while a gesture runs, or while the text can not be read.
  sync(scene) {
    if (this.inflight || this.gesture) return [];
    const p = this.parsed;
    if (p.kind === "error") return [];
    const plan = p.kind === "empty" ? this.planNewFile(scene) : this.planEdit(p, scene);
    if (!plan) return [];
    this.inflight = { base: this.version, range: plan.range, text: plan.text, sent: plan.sent, order: plan.order };
    return [{ kind: "post", message: { t: "replace", base: this.version, range: plan.range, text: plan.text } }];
  }

  planNewFile(scene) {
    const live = scene.elements.filter((e) => !e.isDeleted);
    if (!live.length) return null;
    const files = {};
    for (const e of live) if (e.fileId && scene.files && scene.files[e.fileId]) files[e.fileId] = scene.files[e.fileId];
    const text = newFileText(scene.elements, files, this.appState());
    const sent = new Map(scene.elements.filter((e) => !e.isDeleted).map((e) => [e.id, versionOf(e)]));
    return { range: [0, this.bytes.length], text, sent, order: live.map((e) => e.id) };
  }

  planEdit(p, scene) {
    const changed = new Map();
    const removed = new Set();
    const added = [];
    const sent = new Map();
    for (const e of scene.elements) {
      const prev = this.synced.get(e.id);
      if (!prev || prev.gone) {
        // New, or deleted earlier and back (the text does not have it).
        if (!e.isDeleted && !(prev && sameVersion(prev, e))) {
          added.push(e);
          sent.set(e.id, versionOf(e));
        }
      } else if (!sameVersion(prev, e)) {
        if (e.isDeleted) {
          removed.add(e.id);
          // Remembered, so that the deleted element is not mistaken for an unsent change.
          sent.set(e.id, { ...versionOf(e), gone: true });
        } else {
          changed.set(e.id, e);
          sent.set(e.id, versionOf(e));
        }
      }
    }
    // Elements the text has that Excalidraw dropped on load stay as they are.
    for (const id of [...changed.keys(), ...removed]) if (!p.byId.has(id)) { changed.delete(id); removed.delete(id); sent.delete(id); }
    const files = this.newFiles(p, scene, [...added, ...changed.values()]);
    if (!added.length && !changed.size && !removed.size && !files.length) return null;

    const live = scene.elements.filter((e) => !e.isDeleted);
    const ops = [];
    const arrayOps = this.planElements(p, { changed, removed, added, live });
    if (arrayOps) ops.push(...arrayOps);
    const filesOp = files.length ? this.planFiles(p, files) : null;
    if (filesOp) ops.push(filesOp);
    if (!ops.length) return null;

    const start = Math.min(...ops.map((o) => o[0]));
    const end = Math.max(...ops.map((o) => o[1]));
    let segment = p.bytes.slice(start, end);
    for (const op of [...ops].sort((a, b) => b[0] - a[0])) {
      segment = applyEditBytes(segment, [op[0] - start, op[1] - start, op[2]]);
    }
    return { range: [start, end], text: decode(segment), sent, order: live.map((e) => e.id) };
  }

  // Files of the scene that an element uses and the text does not have yet.
  newFiles(p, scene, elements) {
    if (!scene.files) return [];
    const have = new Set(p.filesNode ? p.filesNode.fields.map((f) => f.key) : []);
    const out = new Map();
    for (const e of scene.elements) {
      if (e.isDeleted || !e.fileId || have.has(e.fileId) || !scene.files[e.fileId]) continue;
      out.set(e.fileId, scene.files[e.fileId]);
    }
    return [...out].map(([id, file]) => ({ id, file }));
  }

  // The `elements` list: one splice from the first to the last item that changes.
  planElements(p, { changed, removed, added, live }) {
    const items = p.items;
    const n = items.length;
    const arrayOf = (pieces) => {
      if (!pieces.length) return "[]";
      if (!p.arrayPretty) return "[" + pieces.join(",") + "]";
      return "[" + p.eol + p.elemIndent + pieces.join(p.sep) + p.eol + (p.unit || "") + "]";
    };
    const whole = (pieces) => [p.elementsNode.start, p.elementsNode.end, arrayOf(pieces)];
    const origin = (item) => decode(p.bytes.subarray(item.start, item.end));
    const json = (e) => elementJson(e, p);
    const addedSet = new Set(added);

    if (n === 0) return added.length ? [whole(added.map(json))] : null;

    // Did the order of the elements the text has change?
    const present = live.filter((e) => p.byId.has(e.id) && !removed.has(e.id)).map((e) => e.id);
    const presentSet = new Set(present);
    const baseline = this.order.filter((id) => presentSet.has(id));
    const reordered = present.length !== baseline.length || present.some((id, k) => id !== baseline[k]);
    if (reordered) {
      const pieces = [];
      const used = new Set();
      for (const e of live) {
        const item = p.byId.get(e.id);
        if (item) {
          used.add(e.id);
          pieces.push(changed.has(e.id) ? json(e) : origin(item));
        } else if (addedSet.has(e)) {
          pieces.push(json(e));
        }
      }
      for (const item of items) if (item.id === null || (!used.has(item.id) && !removed.has(item.id))) pieces.push(origin(item));
      return [whole(pieces)];
    }

    // Where each new element goes: after the nearest visible element before it that the text has.
    const after = new Map();
    const inText = (id) => p.byId.has(id) && !removed.has(id);
    let anchor = -1;
    for (const e of live) {
      if (inText(e.id)) {
        anchor = p.byId.get(e.id).index;
      } else if (addedSet.has(e)) {
        if (!after.has(anchor)) after.set(anchor, []);
        after.get(anchor).push(e);
      }
    }
    // Only new elements: each group is an insertion where its anchor ends.
    if (!changed.size && !removed.size) {
      const ops = [];
      for (const [k, group] of after) {
        const pieces = group.map(json);
        if (k < 0) ops.push([items[0].start, items[0].start, pieces.join(p.sep) + p.sep]);
        else ops.push([items[k].end, items[k].end, p.sep + pieces.join(p.sep)]);
      }
      return ops;
    }
    const touched = [];
    for (const id of [...changed.keys(), ...removed]) touched.push(p.byId.get(id).index);
    for (const k of after.keys()) touched.push(Math.max(k, 0));
    let lo = Math.min(...touched);
    let hi = Math.max(...touched);
    for (;;) {
      const pieces = [];
      const addsBefore = lo === 0 ? after.get(-1) || [] : [];
      for (const e of addsBefore) pieces.push(json(e));
      for (let k = lo; k <= hi; k++) {
        const item = items[k];
        if (!(item.id !== null && removed.has(item.id))) {
          pieces.push(item.id !== null && changed.has(item.id) ? json(changed.get(item.id)) : origin(item));
        }
        for (const e of after.get(k) || []) pieces.push(json(e));
      }
      if (!pieces.length) {
        if (lo === 0 && hi === n - 1) return [whole([])];
        if (lo > 0) lo -= 1;
        else hi += 1;
        continue;
      }
      return [[items[lo].start, items[hi].end, pieces.join(p.sep)]];
    }
  }

  // New entries in `files`.
  planFiles(p, files) {
    const entry = (f) => {
      const value = jsonIn(f.file, p, p.unit ? p.unit + p.unit : "");
      return JSON.stringify(f.id) + (p.pretty ? ": " : ":") + value;
    };
    const entries = files.map(entry);
    if (p.filesNode) {
      const fields = p.filesNode.fields;
      if (!fields.length) {
        if (!p.pretty) return [p.filesNode.start, p.filesNode.end, "{" + entries.join(",") + "}"];
        const inner = p.unit + p.unit;
        return [p.filesNode.start, p.filesNode.end, "{" + p.eol + inner + entries.join("," + p.eol + inner) + p.eol + p.unit + "}"];
      }
      const last = fields[fields.length - 1].node.end;
      const sep = p.pretty ? "," + p.eol + p.unit + p.unit : ",";
      return [last, last, sep + entries.join(sep)];
    }
    // The text has no `files` field: add one after the last field.
    const last = p.fields[p.fields.length - 1];
    const at = last.node.end;
    const body = p.pretty ? "{" + p.eol + p.unit + p.unit + entries.join("," + p.eol + p.unit + p.unit) + p.eol + p.unit + "}" : "{" + entries.join(",") + "}";
    return [at, at, (p.pretty ? "," + p.eol + p.unit : ",") + '"files"' + (p.pretty ? ": " : ":") + body];
  }
}
