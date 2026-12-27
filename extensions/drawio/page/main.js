// The page of the draw.io editor. It runs the open source editor from github.com/jgraph/drawio
// as it ships, and drives it from the text Margin holds: what Margin sends is applied to the
// live diagram, and what the person does in the diagram is sent back as `replace`. The logic is
// in model.js; this file is the part that needs the editor.
import { Model } from "./model.js";
import { newFile } from "./doc.js";
import { FirstView } from "./fit.js";
import { Reporter, describe } from "./selection.js";

const model = new Model();
const reporter = new Reporter();
const errorBox = document.getElementById("marginError");

let ui = null;
let fileName = "diagram.drawio";
let readOnly = false;
let queue = [];
// The live diagram is being changed by this page, not by the person.
let applying = false;
let loading = false;
// The ids of the cells the live page had when the text last matched it.
let known = new Set();
let mouseDown = false;
let editing = false;
let gestureTimer = 0;
let selectionPending = false;
let darkMode = null;

function post(message) {
  window.margin.post(message);
}

function log(message) {
  post({ t: "log", message: String(message) });
}

window.addEventListener("error", (event) => log(`error: ${event.message} at ${event.filename}:${event.lineno}`));
window.addEventListener("unhandledrejection", (event) => log(`rejection: ${event.reason && (event.reason.stack || event.reason)}`));
document.addEventListener("securitypolicyviolation", (event) => log(`refused: ${event.violatedDirective} ${event.blockedURI}`));

// --- What Margin sends ---------------------------------------------------------------------

function applyTheme(effect) {
  const root = document.documentElement;
  for (const [name, value] of Object.entries(effect.vars)) root.style.setProperty("--margin-" + name, value);
  darkMode = effect.dark;
  root.style.colorScheme = darkMode ? "dark" : "light";
  // Only the editor's mode changes. Its settings in the browser and the file stay as they are.
  if (ui) ui.setDarkMode(darkMode);
}

function receive(message) {
  if (!ui && message.t !== "theme") {
    queue.push(message);
    return;
  }
  try {
    handle(message);
  } catch (error) {
    log(`${message.t}: ${error && (error.stack || error)}`);
  }
}

function handle(message) {
  switch (message.t) {
    case "init":
      fileName = (message.file || "diagram.drawio").split("/").pop();
      readOnly = !!message.readOnly;
      run(model.theme(message.theme));
      reporter.reset();
      run(model.init(message.text, message.version));
      reportSelection();
      break;
    case "changed":
      run(model.changed(message.changes, message.version));
      reportSelection();
      break;
    case "rebase":
      run(model.rebase(message.text, message.version));
      reportSelection();
      break;
    case "theme":
      run(model.theme(message.theme));
      break;
  }
}

function run(effects) {
  for (const effect of effects) {
    switch (effect.kind) {
      case "post":
        post(effect.message);
        break;
      case "load":
        load(effect.text, !!effect.empty);
        break;
      case "apply":
        applyPage(effect);
        break;
      case "error":
        showError(effect);
        break;
      case "theme":
        applyTheme(effect);
        break;
    }
  }
}

function showError({ message, line }) {
  errorBox.replaceChildren();
  const title = document.createElement("h2");
  title.textContent = "This file can not be shown as a diagram";
  const where = document.createElement("p");
  where.textContent = line ? `Line ${line}: ${message}` : message;
  const hint = document.createElement("p");
  hint.textContent = "The file is unchanged. Choose Source to fix it, then choose Rendered.";
  errorBox.append(title, where, hint);
  errorBox.hidden = false;
}

// --- The live diagram ----------------------------------------------------------------------

function graph() {
  return ui.editor.graph;
}

function currentIndex() {
  return ui.pages && ui.currentPage ? ui.pages.indexOf(ui.currentPage) : 0;
}

function allCells() {
  // The cells of the live page in the order the editor writes them: depth first.
  const out = [];
  const visit = (cell) => {
    out.push(cell);
    const count = graph().model.getChildCount(cell);
    for (let i = 0; i < count; i++) visit(graph().model.getChildAt(cell, i));
  };
  visit(graph().model.getRoot());
  return out;
}

// The id the file gives the live page: the editor's own unless the file has none.
function pageKey(page) {
  const id = page.getId();
  if (model.hasPage(id) || !model.doc || model.doc.pages.length !== ui.pages.length) return id;
  return model.doc.pages[ui.pages.indexOf(page)].id;
}

function pageXml(page) {
  if (page === ui.currentPage) return mxUtils.getXml(ui.editor.getGraphXml());
  return mxUtils.getXml(new mxCodec().encode(new mxGraphModel(page.root)));
}

// The person added, removed, renamed or moved a page.
function sendPages() {
  const compressed = !!model.doc && model.doc.pages.some((page) => page.compressed);
  const pages = ui.pages.map((page) => {
    const id = pageKey(page);
    const entry = { id, name: page.getName() };
    if (!model.hasPage(id)) {
      const xml = pageXml(page);
      entry.content = compressed ? Graph.compress(xml) : xml;
    }
    return entry;
  });
  if (model.doc && model.doc.top.name !== "mxfile") log("a page was changed in a file that is a bare graph model; the file keeps its one page");
  run(model.localPages(pages));
}

// --- The first view -----------------------------------------------------------------------

// The editor fits the diagram when it loads, against the size its container has then. A tab opened
// in the background has no real size yet (the fit comes out at 11%), so the view is made again
// once the size has held, the way a front open shows it, until the person touches the view.
// fit.js holds the rule.
const firstView = new FirstView();
let fitTimer = 0;
let loaded = false;

function fitCheck() {
  fitTimer = 0;
  // Check readiness first: due() counts the fit as made, so a fit that comes due before the file
  // has loaded would be lost.
  if (!ui || !loaded) return;
  if (!firstView.due(performance.now())) return;
  try {
    // What a load does: start at 100% (the fit only works from there, it does not zoom back in
    // from a small scale), then fit the diagram to the container and put the scroll where a load
    // puts it. These change the view only, and onChange ignores view changes, so no `replace` is
    // sent.
    graph().zoomTo(1);
    ui.fitInitialView();
    ui.resetScrollbars();
  } catch (error) {
    log(`first view: ${error && (error.stack || error)}`);
  }
}

function feedSize() {
  const box = graph().container;
  firstView.size(box.clientWidth, box.clientHeight, performance.now());
  clearTimeout(fitTimer);
  fitTimer = setTimeout(fitCheck, firstView.settle + 10);
}

let watchingView = false;
function watchFirstView() {
  if (watchingView) return;
  watchingView = true;
  new ResizeObserver(feedSize).observe(graph().container);
  for (const type of ["pointerdown", "wheel", "keydown"]) window.addEventListener(type, () => firstView.touch(), true);
  feedSize();
}

// A page that cannot go on tells Margin once, and Margin shows its Reload card.
let failedSent = false;
function fail(message) {
  if (failedSent) return;
  failedSent = true;
  post({ t: "failed", message: String(message).slice(0, 400) });
}

// The editor has 10 s of visible time to come up. A web view outside a window pauses its timers,
// so only time spent visible counts.
function watchStart() {
  let visibleMs = 0;
  let last = performance.now();
  const tick = setInterval(() => {
    const now = performance.now();
    if (document.visibilityState === "visible") visibleMs += Math.min(now - last, 1000);
    last = now;
    if (ui || failedSent) return clearInterval(tick);
    if (visibleMs >= 10000) {
      clearInterval(tick);
      fail("the editor did not start within 10 s");
    }
  }, 500);
}


// The text of a cell's label: an HTML label is read in an inert document, so nothing in it runs.
function plainLabel(cell) {
  const value = graph().convertValueToString(cell);
  if (typeof value !== "string" || !value) return "";
  if (!graph().isHtmlLabel(cell)) return value;
  return new DOMParser().parseFromString(value, "text/html").body.textContent || "";
}

// Tells Margin which cells are selected on the current page, when that differs from the last
// report. Nothing here reaches the model, so a selection cannot cause a `replace`. A report waits
// while the person drags or types; the end of the gesture sends it.
function reportSelection() {
  if (!ui || !ui.currentPage || loading || applying) return;
  if (mouseDown || editing) {
    selectionPending = true;
    return;
  }
  selectionPending = false;
  try {
    const live = graph().model;
    const chosen = new Set(graph().getSelectionCells().filter((cell) => live.contains(cell) && cell !== live.getRoot()));
    const cells = chosen.size ? allCells().filter((cell) => chosen.has(cell)) : [];
    const records = cells.map((cell) => ({ id: cell.getId(), label: plainLabel(cell), edge: live.isEdge(cell) }));
    const page = { id: pageKey(ui.currentPage), name: ui.currentPage.getName() };
    const message = reporter.next(describe(records, page, fileName));
    if (message) post(message);
  } catch (error) {
    log(`selection: ${error && (error.stack || error)}`);
  }
}

function resetKnown() {
  known = new Set(allCells().map((cell) => cell.getId()));
}

function compact(cell) {
  return mxUtils.getXml(new mxCodec().encode(cell));
}

function load(text, empty) {
  errorBox.hidden = true;
  reporter.reset();
  loading = true;
  try {
    const keep = ui.pages ? currentIndex() : 0;
    Editor.compressXml = !empty && model.doc.pages.some((page) => page.compressed);
    const file = new LocalFile(ui, empty ? ui.emptyDiagramXml : text, fileName, true);
    ui.fileLoaded(file);
    if (keep > 0 && ui.pages && ui.pages[keep]) ui.selectPage(ui.pages[keep]);
    ui.editor.setModified(false);
    ui.editor.undoManager.clear();
    ui.editor.graph.setEnabled(!readOnly);
    resetKnown();
    const firstLoad = !loaded;
    loaded = true;
    // A size that settled before the file loaded was not fitted; let it be fitted now.
    if (firstLoad && watchingView) feedSize();
  } finally {
    loading = false;
  }
}

// Brings page `effect.page` of the live diagram to `effect.xml`, changing only the cells that
// differ and none the person holds (`effect.skip`). One transaction, so the page, zoom, scroll
// and selection stay.
function applyPage(effect) {
  const page = ui.pages ? ui.pages.find((p) => p.getId() === effect.id) || ui.pages[effect.page] : null;
  const doc = mxUtils.parseXml(effect.xml);
  const next = new mxCodec(doc).decode(doc.documentElement);
  if (!page || page !== ui.currentPage) {
    if (page) page.root = next.getRoot();
    return;
  }
  const live = graph().model;
  const skip = new Set(effect.skip);
  applying = true;
  live.beginUpdate();
  try {
    const wanted = [];
    const visit = (cell) => {
      wanted.push(cell);
      for (let i = 0; i < next.getChildCount(cell); i++) visit(next.getChildAt(cell, i));
    };
    visit(next.getRoot());
    const ids = new Set(wanted.map((cell) => cell.getId()));
    for (const cell of wanted) {
      const id = cell.getId();
      if (skip.has(id) || cell === next.getRoot()) continue;
      const parentId = next.getParent(cell).getId();
      const parent = live.getCell(parentId);
      const index = next.getParent(cell).children.indexOf(cell);
      const existing = live.getCell(id);
      if (!parent) continue;
      if (!existing) {
        const copy = cell.clone();
        copy.setId(id);
        live.add(parent, copy, Math.min(index, live.getChildCount(parent)));
        continue;
      }
      if (compact(existing) !== compact(cell)) {
        live.setValue(existing, cell.cloneValue());
        live.setStyle(existing, cell.getStyle());
        if (cell.getGeometry()) live.setGeometry(existing, cell.getGeometry().clone());
        live.setCollapsed(existing, cell.isCollapsed());
        live.setVisible(existing, cell.isVisible());
      }
      if (live.getParent(existing) !== parent || live.getParent(existing).children.indexOf(existing) !== Math.min(index, live.getChildCount(parent) - 1)) {
        live.add(parent, existing, Math.min(index, live.getChildCount(parent)));
      }
    }
    // The ends of the edges, once every cell they can name is there.
    for (const cell of wanted) {
      const id = cell.getId();
      const edge = live.getCell(id);
      if (skip.has(id) || !cell.isEdge() || !edge) continue;
      for (const source of [true, false]) {
        const end = cell.getTerminal(source);
        const wantedEnd = end ? live.getCell(end.getId()) : null;
        if (live.getTerminal(edge, source) !== wantedEnd) live.setTerminal(edge, wantedEnd, source);
      }
    }
    for (const cell of allCells().reverse()) {
      const id = cell.getId();
      if (!ids.has(id) && !skip.has(id) && cell !== live.getRoot()) live.remove(cell);
    }
  } finally {
    live.endUpdate();
    applying = false;
  }
  ui.editor.undoManager.clear();
  resetKnown();
}

// What the person did: one change event of the model is one action.
function onChange(sender, event) {
  if (applying || loading || !ui.currentFile) return;
  const edit = event.getProperty("edit");
  const changes = (edit && edit.changes) || [];
  if (changes.some((change) => PAGE_STRUCTURE.has(nameOf(change)))) {
    sendPages();
    resetKnown();
    return;
  }
  if (changes.some((change) => isViewChange(change))) {
    resetKnown();
    return;
  }
  const dirty = new Map();
  for (const change of changes) {
    const cell = change.cell || change.child;
    if (cell && cell.getId && graph().model.contains(cell)) dirty.set(cell.getId(), cell);
  }
  const cells = allCells();
  const order = cells.map((cell) => cell.getId());
  const live = new Set(order);
  const removed = [...known].filter((id) => !live.has(id));
  if (dirty.size === 0 && removed.length === 0) return;
  const pageId = ui.currentPage ? pageKey(ui.currentPage) : "";
  const change = { order, removed, xml: {} };
  for (const [id, cell] of dirty) change.xml[id] = compact(cell);
  if (model.isCompressed(pageId)) {
    change.whole = Graph.compress(mxUtils.getXml(ui.editor.getGraphXml()));
  }
  if (!model.doc) {
    change.full = newFile(mxUtils.getXml(ui.editor.getGraphXml()), ui.currentPage ? ui.currentPage.getId() : "page", ui.currentPage ? ui.currentPage.getName() : "Page-1");
  }
  known = live;
  run(model.localEdit(pageId, change));
}

const PAGE_STRUCTURE = new Set(["RenamePage", "MovePage", "ChangePage", "ChangePageId", "ChangePageGroup", "ReplaceDiagram"]);

function nameOf(change) {
  return change && change.constructor && change.constructor.name;
}

function isViewChange(change) {
  const name = nameOf(change);
  return change instanceof mxRootChange || name === "SelectPage" || name === "ChangePageView" || name === "ChangePageRoot";
}

// --- Mouse and label editor: changes from outside wait until the person is done ---------------

function gestureChanged() {
  clearTimeout(gestureTimer);
  if (mouseDown || editing) {
    model.startGesture();
    return;
  }
  // After the editor's own handlers have committed what the gesture did.
  gestureTimer = setTimeout(() => {
    if (!mouseDown && !editing) {
      try {
        run(model.endGesture());
        if (selectionPending) reportSelection();
      } catch (error) {
        log(`gesture: ${error && (error.stack || error)}`);
      }
    }
  }, 0);
}

function watchGestures() {
  const down = () => {
    mouseDown = true;
    gestureChanged();
  };
  const up = (event) => {
    // A blur of the window, not of a field inside it.
    if (event.type === "blur" && event.target !== window) return;
    mouseDown = false;
    gestureChanged();
  };
  window.addEventListener("mousedown", down, true);
  window.addEventListener("touchstart", down, true);
  for (const type of ["mouseup", "touchend", "touchcancel", "dragend", "blur"]) window.addEventListener(type, up, true);
  graph().addListener(mxEvent.EDITING_STARTED, () => {
    editing = true;
    gestureChanged();
  });
  graph().addListener(mxEvent.EDITING_STOPPED, () => {
    editing = false;
    gestureChanged();
  });
}

// ⌘Z and ⇧⌘Z are Margin's: the editor's key handler must not take them, and the page must not
// mark them handled, so WebKit reports them unhandled and Margin's Edit menu sends Undo or Redo
// to the text.
function releaseUndoKeys() {
  window.addEventListener(
    "keydown",
    (event) => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key !== "z" && key !== "y") return;
      if (graph().isEditing()) return;
      event.stopImmediatePropagation();
    },
    true,
  );
}

// --- Start ---------------------------------------------------------------------------------

// What the editor shows that Margin owns or that leads out of the page.
function customize() {
  ui.setCompactMode(true, false, 0);
  // Undo and redo are Margin's, for the text. The editor's own history would hold a second one.
  const add = ui.menus.addMenuItems;
  ui.menus.addMenuItems = function (menu, keys, ...rest) {
    let items = keys.filter((key) => key !== "undo" && key !== "redo");
    if (items[0] === "-") items = items.slice(1);
    return add.call(this, menu, items, ...rest);
  };
  // Links leave the page through Margin; the page itself never navigates.
  const openOut = (url) => {
    if (typeof url === "string" && /^(https?|mailto):/i.test(url)) post({ t: "open", url });
  };
  ui.openLink = (url) => openOut(url);
  // A stand-in window, so code that writes into the result of window.open does not throw.
  window.open = (url) => {
    openOut(String(url || ""));
    return { document: { write() {}, writeln() {}, close() {}, open() {} }, close() {}, focus() {}, print() {} };
  };
  const leave = (event) => {
    const link = event.target && event.target.closest ? event.target.closest("a[href]") : null;
    if (!link || link.hasAttribute("download") || (event.target.closest && event.target.closest("[contenteditable]"))) return;
    if (!/^(https?|mailto):/i.test(link.href)) return;
    event.preventDefault();
    openOut(link.href);
  };
  window.addEventListener("click", leave, true);
  window.addEventListener("auxclick", leave, true);
  for (const item of ui.menubar.container.querySelectorAll("a")) {
    if (item.textContent.trim() === "Help") item.style.display = "none";
  }
}

function started(editor) {
  ui = editor;
  customize();
  ui.editor.graph.model.addListener(mxEvent.CHANGE, onChange);
  graph().getSelectionModel().addListener(mxEvent.CHANGE, reportSelection);
  ui.editor.addListener("pageSelected", reportSelection);
  watchGestures();
  releaseUndoKeys();
  watchFirstView();
  if (darkMode !== null) ui.setDarkMode(darkMode);
  const waiting = queue;
  queue = [];
  for (const message of waiting) receive(message);
}

window.margin.receive = receive;
window.margin.flush();
window.addEventListener("load", () => {
  try {
    App.main(started);
  } catch (error) {
    log(`start: ${error && (error.stack || error)}`);
    fail(`the editor threw while starting: ${error && error.message ? error.message : error}`);
  }
  watchStart();
});
post({ t: "ready" });
