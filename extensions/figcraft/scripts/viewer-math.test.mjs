// Tests of the viewer's pure math. Run: node --test extensions/figcraft/scripts/
import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { zoomAt, fitView, resizeView, clampScale } = require("../app/src/viewer.js");

test("zooming keeps the point under the pointer still", () => {
  const view = { s: 1, x: 10, y: 20 };
  const next = zoomAt(view, 2, 300, 200);
  // The picture point under (300, 200) is the same before and after.
  assert.equal((300 - view.x) / view.s, (300 - next.x) / next.s);
  assert.equal((200 - view.y) / view.s, (200 - next.y) / next.s);
  assert.equal(next.s, 2);
});

test("the scale stays between 2 % and 6400 %", () => {
  assert.equal(clampScale(0.0001), 0.02);
  assert.equal(clampScale(1000), 64);
  assert.equal(zoomAt({ s: 63, x: 0, y: 0 }, 10, 0, 0).s, 64);
  assert.equal(zoomAt({ s: 0.03, x: 0, y: 0 }, 0.01, 0, 0).s, 0.02);
});

test("a clamped zoom still keeps the point still", () => {
  const view = { s: 60, x: -5, y: -7 };
  const next = zoomAt(view, 5, 40, 90);
  assert.equal(next.s, 64);
  assert.ok(Math.abs((40 - view.x) / view.s - (40 - next.x) / next.s) < 1e-9);
});

test("fit centres the picture and leaves a margin", () => {
  const v = fitView(1000, 500, 1200, 800);
  assert.ok(Math.abs(v.s - (1200 - 96) / 1000) < 1e-12);
  assert.ok(Math.abs(v.x - (1200 - 1000 * v.s) / 2) < 1e-9);
  assert.ok(Math.abs(v.y - (800 - 500 * v.s) / 2) < 1e-9);
});

test("a window smaller than the margin still fits", () => {
  const v = fitView(1000, 1000, 40, 40);
  assert.ok(v.s > 0 && 1000 * v.s <= 40);
});

test("a resize keeps the centre", () => {
  const view = { s: 2, x: 100, y: 50 };
  const next = resizeView(view, 800, 600, 1000, 700);
  const before = (400 - view.x) / view.s;
  const after = (500 - next.x) / next.s;
  assert.equal(before, after);
});
