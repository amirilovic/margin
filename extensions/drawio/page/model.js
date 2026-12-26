// What the page knows about the file and how it turns what the person does into what it sends
// Margin. No DOM here, so it runs under node in the tests.
//
// The text is the file as Margin holds it. The page only asks for changes with `replace`, naming
// the version of the text it computed them from, and Margin answers with `changed` for every
// change (its own included) or with `rebase` when the version was old. One `replace` is in
// flight at a time. Cells the person changed while it was in flight wait in `pending`, keyed by
// page and cell, and are written against whatever text comes back, so an agent's change to other
// cells is never overwritten and the person's change to a cell is never lost.
import { DocError, XmlError, byteOffset, applyEdit, cellEdit, charIndex, graphText, pagesEdit, parseDoc, wholeEdit } from "./doc.js";

const PAGES = "\u0000pages";

export class Model {
  constructor() {
    this.text = "";
    this.version = 0;
    this.doc = null;
    this.error = null;
    // The person is dragging or typing a label; changes to the diagram wait until it ends.
    this.gesture = false;
    this.inflight = null;
    // Page id -> { xml, removed, order, whole, full }; PAGES -> the pages the editor has
    this.pending = new Map();
    // Ids of the pages whose text changed under the live diagram and wait to be applied.
    this.stale = new Set();
    this.reloadWanted = false;
  }

  // Margin's `init`.
  init(text, version) {
    this.inflight = null;
    this.pending.clear();
    this.stale.clear();
    this.reloadWanted = false;
    this.text = text;
    this.version = version;
    return this.reparse(true);
  }

  // Margin's `theme`, and the theme in `init`: the editor's dark or light mode. The file is not
  // touched.
  theme(theme) {
    return [{ kind: "theme", dark: !!theme && theme.mode === "dark", vars: (theme && theme.vars) || {} }];
  }

  // Margin's `changed`.
  changed(changes, version) {
    const before = this.doc;
    const own = this.inflight;
    for (const change of changes) this.text = applyEdit(this.text, [change.range[0], change.range[1], change.text]);
    this.version = version;
    // Margin may write a `replace` as a smaller change than it was sent (it drops the bytes the
    // text already had), so the echo is recognised by the text it leaves.
    const echo = own && version === own.base + 1 && this.text === own.expected;
    if (echo) {
      this.inflight = null;
      this.doc = this.safeParse();
      return [...this.flush(), ...this.settle()];
    }
    return this.reparse(false, before);
  }

  // Margin's `rebase`: the last `replace` was refused. The text is as it is.
  rebase(text, version) {
    const before = this.doc;
    if (this.inflight) {
      // The refused change is older than what waits in `pending`, so it goes underneath.
      const { page, change } = this.inflight;
      const newer = this.pending.get(page);
      this.pending.delete(page);
      this.mergePending(page, change);
      if (newer) {
        if (page === PAGES) this.pending.set(PAGES, newer);
        else this.mergePending(page, newer);
      }
      this.inflight = null;
    }
    this.text = text;
    this.version = version;
    return this.reparse(false, before);
  }

  safeParse() {
    try {
      this.error = null;
      return parseDoc(this.text);
    } catch (error) {
      if (error instanceof XmlError || error instanceof DocError) {
        this.error = { message: error.message, line: error.line };
        return null;
      }
      throw error;
    }
  }

  // The text changed in a way the live diagram does not know. `before` is the structure it had.
  reparse(fresh, before = null) {
    const blank = this.text.trim() === "";
    const doc = blank ? null : this.safeParse();
    if (blank) this.error = null;
    this.doc = doc;
    if (!doc) {
      if (!blank) return [{ kind: "error", ...this.error }];
      return [{ kind: "load", text: "", empty: true }, ...this.flush()];
    }
    if (fresh || !before || !sameShape(before, doc)) {
      this.stale.clear();
      return this.gesture ? this.hold() : [{ kind: "load", text: this.text }, ...this.flush()];
    }
    doc.pages.forEach((page, i) => {
      if (page.compressed) {
        if (page.element && text(this.text, page.element) !== text(before.text, before.pages[i].element)) this.reloadWanted = true;
      } else if (page.graph.inner !== before.pages[i].graph.inner) {
        this.stale.add(i);
      }
    });
    return [...this.flush(), ...this.settle()];
  }

  hold() {
    this.reloadWanted = true;
    return [];
  }

  // The effects that bring the live diagram up to the text, when no gesture is going on.
  settle() {
    if (this.gesture) return [];
    if (this.reloadWanted) {
      this.reloadWanted = false;
      this.stale.clear();
      return [{ kind: "load", text: this.text }];
    }
    const effects = [];
    for (const index of [...this.stale].sort((a, b) => a - b)) {
      const xml = this.doc ? graphText(this.doc, index) : null;
      if (xml === null) continue;
      const id = this.doc.pages[index].id;
      effects.push({ kind: "apply", page: index, id, xml, skip: this.mine(id) });
    }
    this.stale.clear();
    return effects;
  }

  // The keys of the cells of a page that the person changed and the text does not hold yet.
  mine(id) {
    const keys = new Set();
    for (const change of [this.inflight && this.inflight.page === id ? this.inflight.change : null, this.pending.get(id)]) {
      if (!change) continue;
      for (const key of Object.keys(change.xml || {})) keys.add(key);
      for (const key of change.removed || []) keys.add(key);
    }
    return [...keys];
  }

  // The page's `mousedown` and the opening of a label editor.
  startGesture() {
    this.gesture = true;
  }

  // The mouse is up and the editor closed, and the editor's own handlers ran.
  endGesture() {
    this.gesture = false;
    return this.settle();
  }

  pageOf(id) {
    if (!this.doc) return null;
    if (this.doc.top.name !== "mxfile") return this.doc.pages[0] || null;
    return this.doc.pages.find((page) => page.id === id) || null;
  }

  isCompressed(id) {
    const page = this.pageOf(id);
    return !!page && page.compressed;
  }

  // Whether the file has a page with this id.
  hasPage(id) {
    return !!this.pageOf(id);
  }

  // The person added, removed, renamed or moved a page: `pages` is `[{ id, name, content }]`.
  localPages(pages) {
    this.pending.set(PAGES, { pages });
    return this.inflight ? [] : this.flush();
  }

  // What the person did in the live diagram: a change to the cells of the page with this id.
  // `change` is `{ xml, removed, order }`, or `{ whole }` for a compressed page, or `{ full }`
  // for a file that has no diagram yet.
  localEdit(index, change) {
    this.mergePending(index, change);
    return this.inflight ? [] : this.flush();
  }

  mergePending(index, change) {
    if (index === PAGES) {
      if (!this.pending.has(PAGES)) this.pending.set(PAGES, change);
      return;
    }
    const old = this.pending.get(index);
    if (!old) {
      this.pending.set(index, { xml: { ...(change.xml || {}) }, removed: [...(change.removed || [])], order: change.order, whole: change.whole, full: change.full });
      return;
    }
    // Later wins, cell by cell.
    const xml = { ...old.xml, ...(change.xml || {}) };
    const removed = new Set([...old.removed, ...(change.removed || [])]);
    for (const key of Object.keys(change.xml || {})) removed.delete(key);
    for (const key of change.removed || []) delete xml[key];
    this.pending.set(index, {
      xml,
      removed: [...removed],
      order: change.order || old.order,
      whole: change.whole ?? old.whole,
      full: change.full ?? old.full,
    });
  }

  // Sends the next pending change, if nothing is in flight.
  flush() {
    while (!this.inflight && this.pending.size > 0) {
      // The list of pages first, since the cells belong to the pages it names.
      const [index, change] = this.pending.has(PAGES) ? [PAGES, this.pending.get(PAGES)] : [...this.pending.entries()][0];
      this.pending.delete(index);
      const edit = this.editFor(index, change);
      if (!edit) continue;
      const range = [byteOffset(this.text, edit[0]), byteOffset(this.text, edit[1])];
      this.inflight = { base: this.version, range, text: edit[2], page: index, change, expected: applyEdit(this.text, [range[0], range[1], edit[2]]) };
      return [{ kind: "post", message: { t: "replace", base: this.version, range, text: edit[2] } }];
    }
    return [];
  }

  editFor(index, change) {
    if (this.text.trim() === "") {
      return change.full ? [0, this.text.length, change.full] : null;
    }
    if (index === PAGES) return this.doc ? pagesEdit(this.text, this.doc, change.pages) : null;
    const page = this.pageOf(index);
    if (!page) return null;
    if (page.compressed) return change.whole === undefined ? null : wholeEdit(this.text, page, change.whole);
    return cellEdit(this.text, page, change);
  }
}

function text(source, element) {
  return source.slice(element.start, element.end);
}

// The same pages in the same form: only the cells of a page differ.
function sameShape(a, b) {
  if (a.top.name !== b.top.name || a.pages.length !== b.pages.length) return false;
  return a.pages.every((page, i) => {
    const other = b.pages[i];
    return page.id === other.id && page.name === other.name && page.compressed === other.compressed;
  });
}

export { charIndex };
