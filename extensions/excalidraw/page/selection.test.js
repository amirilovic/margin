import assert from "node:assert/strict";
import { test } from "node:test";
import { Reporter, describe, shorten } from "./selection.js";

const el = (id, type = "rectangle", extra = {}) => ({ id, type, isDeleted: false, ...extra });
const scene = [
  el("a"),
  el("b", "ellipse"),
  el("c", "text", { text: "  Hello world\nsecond line" }),
  el("d", "arrow"),
  el("e", "diamond"),
];
const pick = (...ids) => Object.fromEntries(ids.map((id) => [id, true]));

test("one shape is named by its type", () => {
  const d = describe(scene, pick("b"), "plan.excalidraw");
  assert.equal(d.label, "Ellipse");
  assert.equal(d.address, "b");
  assert.match(d.about, /^The person selected Ellipse in plan\.excalidraw, in the Excalidraw editor: the elements with id b in its "elements" array\. Only these are selected\.$/);
});

test("a text element is named by its first line", () => {
  assert.equal(describe(scene, pick("c"), "f").label, "Hello world");
});

test("a shape with bound text is named by that text", () => {
  const elements = [el("box", "rectangle", { boundElements: [{ id: "t", type: "text" }] }), el("t", "text", { text: "Server" })];
  assert.equal(describe(elements, pick("box"), "f").label, "Server");
});

test("a frame is named by its name, and types have words", () => {
  assert.equal(describe([el("f", "frame", { name: "Intro" })], pick("f"), "x").label, "Intro");
  assert.equal(describe([el("f", "frame")], pick("f"), "x").label, "Frame");
  assert.equal(describe([el("f", "freedraw")], pick("f"), "x").label, "Drawing");
  assert.equal(describe([el("f", "embeddable")], pick("f"), "x").label, "Embed");
  assert.equal(describe([el("f", "image")], pick("f"), "x").label, "Image");
});

test("a long label is cut at 40 characters", () => {
  const long = "x".repeat(60);
  assert.equal(shorten(long), "x".repeat(40) + "…");
  assert.equal(shorten("x".repeat(40)), "x".repeat(40));
});

test("three of five give the three ids in scene order and no others", () => {
  const d = describe(scene, pick("e", "a", "c"), "f");
  assert.equal(d.label, "3 shapes");
  assert.equal(d.address, "a,c,e");
  assert.match(d.about, /the elements with id a, c, e in/);
});

test("deleted elements drop out of the selection", () => {
  const withDeleted = scene.map((e) => (e.id === "c" ? { ...e, isDeleted: true } : e));
  const d = describe(withDeleted, pick("a", "c"), "f");
  assert.equal(d.label, "Rectangle");
  assert.equal(d.address, "a");
  assert.equal(describe(withDeleted, pick("c"), "f"), null);
  assert.equal(describe(scene, pick("gone"), "f"), null);
});

test("nothing selected gives the clear message once", () => {
  const r = new Reporter();
  assert.deepEqual(r.next(describe(scene, {}, "f")), { t: "selection", range: null, label: "" });
  assert.equal(r.next(describe(scene, {}, "f")), null);
});

test("the reporter posts only a real change", () => {
  const r = new Reporter();
  const one = r.next(describe(scene, pick("a"), "f"));
  assert.equal(one.t, "selection");
  assert.equal(one.address, "a");
  assert.equal("range" in one, false);
  assert.equal(r.next(describe(scene, pick("a"), "f")), null);
  assert.equal(r.next(describe(scene, pick("a", "b"), "f")).label, "2 shapes");
  assert.deepEqual(r.next(null), { t: "selection", range: null, label: "" });
});

test("a selection is recomputed after the scene loses a selected id", () => {
  const r = new Reporter();
  r.next(describe(scene, pick("a", "b"), "f"));
  const after = scene.filter((e) => e.id !== "b");
  const m = r.next(describe(after, pick("a", "b"), "f"));
  assert.equal(m.address, "a");
  assert.equal(m.label, "Rectangle");
});

test("reset makes the next report post again", () => {
  const r = new Reporter();
  r.next(null);
  assert.equal(r.next(null), null);
  r.reset();
  assert.deepEqual(r.next(null), { t: "selection", range: null, label: "" });
});
