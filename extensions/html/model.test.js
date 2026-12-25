// The page's model: how it turns what the inspector reports into messages for Margin, and how
// it follows the text Margin sends.
import test from "node:test";
import assert from "node:assert/strict";

import { Model, STALE, shiftSelection } from "./model.js";

const PAGE = "<body><h1 class=\"t\">Title</h1><p>One <b>bold</b> two</p></body>";
const enc = new TextEncoder();
const at = (needle) => enc.encode(PAGE.slice(0, PAGE.indexOf(needle))).length;

function loaded(text = PAGE, version = 3) {
  const model = new Model();
  model.setText(text, version);
  const [load] = model.reload();
  assert.equal(load.kind, "load");
  return model;
}

const posts = (effects) => effects.filter((e) => e.kind === "post").map((e) => e.message);

test("an edit in the page becomes a replace of just that text", () => {
  const model = loaded();
  const effects = model.inspect({
    t: "edit", gen: 1, path: [["body", 1], ["h1", 1]], sig: { tag: "h1", id: "", class: "t" },
    old: "Title", new: "Heading",
  });
  assert.deepEqual(posts(effects), [
    { t: "replace", base: 3, range: [at("Title"), at("Title") + 5], text: "Heading" },
  ]);
});

test("an edit from a replaced page is refused, not applied", () => {
  const model = loaded();
  model.setText(PAGE + " ", 4);
  model.reload();
  const effects = model.inspect({
    t: "edit", gen: 1, path: [["body", 1], ["h1", 1]], sig: { tag: "h1" }, old: "Title", new: "X",
  });
  assert.deepEqual(effects, [{ kind: "fail", reason: STALE }]);
});

test("an edit while a reload is waiting is refused", () => {
  const model = loaded();
  model.applyChanges([{ range: [0, 0], text: " " }], 4);
  model.reloadPending = true;
  const effects = model.inspect({
    t: "delete", gen: 1, path: [["body", 1], ["p", 1]], sig: { tag: "p" },
  });
  assert.deepEqual(effects, [{ kind: "fail", reason: STALE }]);
});

test("an element a script made is not in the source", () => {
  const model = loaded();
  const effects = model.inspect({
    t: "delete", gen: 1, path: [["body", 1], ["h1", 4]], sig: { tag: "h1" },
  });
  assert.equal(effects[0].kind, "fail");
});

test("deleting the selected element replaces its bytes with nothing", () => {
  const model = loaded();
  const effects = model.inspect({
    t: "delete", gen: 1, path: [["body", 1], ["p", 1]], sig: { tag: "p" },
  });
  const messages = posts(effects);
  assert.deepEqual(messages[0], { t: "selection", range: null, label: "" });
  const replace = messages[1];
  assert.equal(replace.t, "replace");
  assert.equal(replace.text, "");
  assert.equal(replace.base, 3);
  assert.equal(PAGE.slice(0, replace.range[0]) + PAGE.slice(replace.range[1]), "<body><h1 class=\"t\">Title</h1></body>");
});

test("selecting reports the element's bytes, label and selector", () => {
  const model = loaded();
  const effects = model.inspect({
    t: "select", gen: 1, path: [["body", 1], ["h1", 1]], sig: { tag: "h1", class: "t" },
    label: "h1.t", selector: "h1.t",
  });
  const [message] = posts(effects);
  assert.equal(message.t, "selection");
  assert.equal(message.address, "h1.t");
  assert.equal(message.label, "h1.t");
  assert.equal(PAGE.slice(message.range[0], message.range[1]), "<h1 class=\"t\">Title</h1>");
});

test("changes from Margin update the text and the selected range", () => {
  const model = loaded();
  model.inspect({
    t: "select", gen: 1, path: [["body", 1], ["p", 1]], sig: { tag: "p" }, label: "p", selector: "p",
  });
  const before = model.selection.range;
  const effects = model.applyChanges([{ range: [0, 0], text: "<!-- x -->" }], 4);
  assert.equal(model.version, 4);
  assert.deepEqual(effects, [{ kind: "scheduleReload" }]);
  assert.deepEqual(model.selection.range, [before[0] + 10, before[1] + 10]);
  assert.equal(model.text.startsWith("<!-- x --><body>"), true);
});

test("a reload waits for typing in the page and skips an unchanged text", () => {
  const model = loaded();
  model.inspect({ t: "editing", gen: 1, on: true });
  model.applyChanges([{ range: [0, 0], text: " " }], 4);
  assert.deepEqual(model.reload(), []);
  assert.deepEqual(model.inspect({ t: "editing", gen: 1, on: false }), [
    { kind: "scheduleReload", now: true },
  ]);
  assert.equal(model.reload()[0].generation, 2);
  assert.deepEqual(model.reload(), []);
});

test("the inspector is configured with the load, scroll and the selection's path", () => {
  const model = loaded();
  model.inspect({
    t: "select", gen: 1, path: [["body", 1], ["p", 1]], sig: { tag: "p" }, label: "p", selector: "p",
  });
  model.inspect({ t: "scroll", x: 0, y: 240 });
  assert.deepEqual(model.configureCommand("#007aff"), {
    gen: 1, accent: "#007aff", scroll: [0, 240], select: "p", path: [["body", 1], ["p", 1]], inspect: true,
  });
});

test("a link goes to Margin", () => {
  const model = loaded();
  assert.deepEqual(posts(model.inspect({ t: "link", gen: 1, href: "file:///a/b.html" })), [
    { t: "open", url: "file:///a/b.html" },
  ]);
});

test("a selection moves with an edit before it and grows with one inside it", () => {
  assert.deepEqual(shiftSelection([10, 40], [0, 2], 0), [8, 38]);
  assert.deepEqual(shiftSelection([10, 40], [20, 25], 11), [10, 46]);
  assert.deepEqual(shiftSelection([10, 40], [50, 60], 0), [10, 40]);
});

const H1 = { path: [["body", 1], ["h1", 1]], sig: { tag: "h1", id: "", class: "t" } };

test("in preview, select, edit, editgap and delete give no effects", () => {
  const model = loaded();
  model.setView("preview");
  assert.deepEqual(model.inspect({ t: "select", gen: 1, ...H1, label: "h1", selector: "h1" }), []);
  assert.equal(model.selection, null);
  assert.deepEqual(model.inspect({ t: "edit", gen: 1, ...H1, old: "Title", new: "X" }), []);
  assert.deepEqual(model.inspect({ t: "editgap", gen: 1, ...H1, gap: 0, old: "Title", new: "X" }), []);
  assert.deepEqual(model.inspect({ t: "delete", gen: 1, ...H1 }), []);
});

test("in preview, links and scroll still work", () => {
  const model = loaded();
  model.setView("preview");
  assert.deepEqual(posts(model.inspect({ t: "link", gen: 1, href: "https://example.com/" })), [
    { t: "open", url: "https://example.com/" },
  ]);
  model.inspect({ t: "scroll", x: 0, y: 40 });
  assert.deepEqual(model.scroll, [0, 40]);
});

test("an edit in progress when switching to preview still commits", () => {
  const model = loaded();
  model.inspect({ t: "editing", gen: 1, on: true });
  model.setView("preview");
  const effects = model.inspect({ t: "edit", gen: 1, ...H1, old: "Title", new: "Heading" });
  assert.deepEqual(posts(effects), [
    { t: "replace", base: 3, range: [at("Title"), at("Title") + 5], text: "Heading" },
  ]);
  // The edit ends: the page reloads with the change.
  assert.deepEqual(model.inspect({ t: "editing", gen: 1, on: false }), [{ kind: "scheduleReload", now: true }]);
});

test("switching to preview clears the selection and turns the inspector off, without a load", () => {
  const model = loaded();
  model.inspect({ t: "select", gen: 1, ...H1, label: "h1.t", selector: "h1.t" });
  const effects = model.setView("preview");
  assert.deepEqual(posts(effects), [
    { t: "selection", range: null, label: "" },
    { t: "configure", command: { inspect: false } },
  ]);
  assert.equal(model.selection, null);
  assert.ok(!effects.some((e) => e.kind === "load" || e.kind === "scheduleReload"));
  assert.deepEqual(model.setView("preview"), []);
});

test("switching back to edit turns the inspector on, without a load", () => {
  const model = loaded();
  model.setView("preview");
  const effects = model.setView("edit");
  assert.deepEqual(posts(effects), [{ t: "configure", command: { inspect: true } }]);
  assert.ok(!effects.some((e) => e.kind === "load" || e.kind === "scheduleReload"));
});

test("a load in preview configures the inspector off with no selection", () => {
  const model = loaded();
  model.inspect({ t: "select", gen: 1, ...H1, label: "h1.t", selector: "h1.t" });
  model.setView("preview");
  const command = model.configureCommand("#007aff");
  assert.equal(command.inspect, false);
  assert.equal(command.select, null);
  assert.equal(command.path, null);
});
