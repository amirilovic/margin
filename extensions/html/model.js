// What the page knows about the document and how it turns what the inspector says into what it
// sends Margin. No DOM here, so it runs under node in the tests. The text is the document as
// Margin holds it. Margin sends every change to it after the fact, and this page only ever asks
// for changes with `replace`, naming the version of the text it computed them from.
import * as source from "./source.js";

export const STALE = "the page was changing; try again";
const NOT_IN_SOURCE = "this element is not in the source; a script made it";

// Where the selected element's bytes are after `edited` was replaced by `newLen` bytes: an edit
// inside the element changes its end, an edit before it moves it.
export function shiftSelection(keep, edited, newLen) {
  const removed = edited[1] - edited[0];
  const shift = (offset) => Math.max(0, offset + newLen - removed);
  if (edited[1] <= keep[0]) return [shift(keep[0]), shift(keep[1])];
  if (edited[0] >= keep[0] && edited[1] <= keep[1]) return [keep[0], shift(keep[1])];
  return keep;
}

export class Model {
  constructor() {
    this.text = "";
    this.version = 0;
    // Counts the loads of the user's frame. The inspector's messages carry the load they came
    // from, and only those from the latest load, with nothing pending, may change the text.
    this.generation = 0;
    // The person is typing in an element; a reload waits until they finish.
    this.editing = false;
    // A reload is waiting for the burst of changes to end.
    this.reloadPending = false;
    // The text the frame last loaded; a reload with the same text is skipped.
    this.loaded = null;
    // The selected element: its path and signature in the page, its label and address, and its
    // bytes in the text.
    this.selection = null;
    this.scroll = [0, 0];
    // "edit" lets the inspector select, edit and delete. "preview" shows the page as a browser
    // does: the inspector is off and none of its messages change anything.
    this.view = "edit";
  }

  // Margin's `view`. Switching to preview clears the selection and turns the inspector off. The
  // frame is not loaded again, so the scroll position stays.
  setView(view) {
    const next = view === "preview" ? "preview" : "edit";
    if (next === this.view) return [];
    this.view = next;
    const effects = next === "preview" ? this.select(null) : [];
    return [...effects, { kind: "post", message: { t: "configure", command: { inspect: next === "edit" } } }];
  }

  // Margin's `init`, `rebase` and `changed`. They return what the page should do.
  setText(text, version) {
    this.text = text;
    this.version = version;
    return this.textChanged();
  }

  applyChanges(changes, version) {
    for (const change of changes) {
      this.text = source.applyEdit(this.text, [change.range[0], change.range[1], change.text]);
      if (this.selection && this.selection.range) {
        this.selection.range = shiftSelection(this.selection.range, change.range, byteLength(change.text));
      }
    }
    this.version = version;
    return this.textChanged();
  }

  textChanged() {
    return [{ kind: "scheduleReload" }];
  }

  // The reload timer fired.
  reload() {
    this.reloadPending = false;
    // Typing in the page goes on undisturbed; the reload runs when it ends.
    if (this.editing && this.loaded !== null) return [];
    if (this.loaded === this.text) return [];
    this.generation += 1;
    this.loaded = this.text;
    return [{ kind: "load", generation: this.generation }];
  }

  // The command for the inspector after a load: the load number, the scroll position and the
  // element to select again, found by its bytes in the text, with its selector as the fallback.
  configureCommand(accent) {
    let path = null;
    if (this.view === "edit" && this.selection && this.selection.range && this.selection.range[0] !== this.selection.range[1]) {
      const found = source.parse(this.text).pathOf(this.selection.range);
      path = found || null;
    }
    return {
      gen: this.generation,
      accent,
      scroll: this.scroll,
      select: this.view === "edit" && this.selection ? this.selection.address || "" : null,
      path,
      inspect: this.view === "edit",
    };
  }

  isCurrent(gen) {
    return gen === this.generation && !this.reloadPending;
  }

  findElement(path, sig) {
    const element = source.parse(this.text).find(path);
    return element && (!sig || !sig.tag || element.matches(sig)) ? element : null;
  }

  // A message from the inspector in the user's frame. Returns the effects: messages for Margin
  // and a refusal when the edit can not be made.
  inspect(message) {
    const gen = message.gen;
    const preview = this.view === "preview";
    // In preview only an edit that was already going on may end and commit.
    if (preview && (message.t === "select" || message.t === "delete")) return [];
    if (preview && (message.t === "edit" || message.t === "editgap") && !this.editing) return [];
    switch (message.t) {
      case "select": {
        if (gen !== this.generation) return [];
        if (!message.path) return this.select(null);
        const element = this.findElement(message.path, message.sig);
        return this.select({
          label: message.label || "",
          address: message.selector || null,
          range: element ? element.range : null,
        });
      }
      case "edit":
      case "editgap": {
        if (!this.isCurrent(gen)) return [{ kind: "fail", reason: STALE }];
        const element = this.findElement(message.path, message.sig);
        if (!element) return [{ kind: "fail", reason: NOT_IN_SOURCE }];
        try {
          const edit =
            message.t === "edit"
              ? source.textEdit(this.text, element, message.old, message.new)
              : source.gapEdit(this.text, element, message.gap, message.old, message.new);
          return edit ? [this.replace(edit)] : [];
        } catch (error) {
          return [{ kind: "fail", reason: error.message }];
        }
      }
      case "delete": {
        if (!this.isCurrent(gen)) return [{ kind: "fail", reason: STALE }];
        const element = this.findElement(message.path, message.sig);
        if (!element) return [{ kind: "fail", reason: NOT_IN_SOURCE }];
        const range = source.deleteRange(this.text, element);
        return [...this.select(null), this.replace([range[0], range[1], ""])];
      }
      case "editing": {
        // From a page already replaced: its edit is gone with it.
        if (gen !== this.generation) return [];
        this.editing = !!message.on;
        return message.on ? [] : [{ kind: "scheduleReload", now: true }];
      }
      case "link":
        return [{ kind: "post", message: { t: "open", url: message.href } }];
      case "scroll":
        this.scroll = [message.x, message.y];
        return [];
      default:
        return [];
    }
  }

  select(selection) {
    this.selection = selection;
    const message = selection
      ? { t: "selection", range: selection.range, label: selection.label, address: selection.address }
      : { t: "selection", range: null, label: "" };
    return [{ kind: "post", message }];
  }

  replace([start, end, text]) {
    return { kind: "post", message: { t: "replace", base: this.version, range: [start, end], text } };
  }
}

function byteLength(text) {
  return new TextEncoder().encode(text).length;
}
