import test from "node:test";
import assert from "node:assert/strict";
import { FirstView } from "./fit.js";

// A fake clock: `at(ms)` sets the time, and every call passes it in.
function make() {
  const view = new FirstView();
  const fits = [];
  let now = 0;
  const api = {
    at(ms) {
      now = ms;
      return api;
    },
    size(w, h) {
      view.size(w, h, now);
      return api;
    },
    poll() {
      const fit = view.due(now);
      if (fit) fits.push(fit);
      return api;
    },
    touch() {
      view.touch();
      return api;
    },
    fits,
  };
  return api;
}

test("a page that gets its size in several steps fits once, at the last size", () => {
  const t = make();
  t.at(0).size(0, 0).poll();
  t.at(100).size(300, 200).poll();
  t.at(200).size(1200, 800).poll();
  t.at(300).size(3440, 1300).poll();
  t.at(400).poll();
  assert.deepEqual(t.fits, []);
  t.at(450).poll();
  t.at(1000).poll();
  assert.deepEqual(t.fits, [{ width: 3440, height: 1300 }]);
});

test("sizes below the minimum are ignored", () => {
  const t = make();
  t.at(0).size(199, 800).poll();
  t.at(10).size(800, 119).poll();
  t.at(1000).poll();
  assert.deepEqual(t.fits, []);
  t.at(1100).size(200, 120).at(1250).poll();
  assert.deepEqual(t.fits, [{ width: 200, height: 120 }]);
});

test("a small size after a good one does not move the fit", () => {
  const t = make();
  t.at(0).size(1000, 600).at(100).size(0, 0).at(150).poll();
  assert.deepEqual(t.fits, [{ width: 1000, height: 600 }]);
});

test("the same size reported again does not delay or repeat the fit", () => {
  const t = make();
  t.at(0).size(1000, 600).at(100).size(1000, 600).at(150).poll();
  assert.equal(t.fits.length, 1);
  t.at(400).size(1000, 600).poll();
  t.at(900).poll();
  assert.equal(t.fits.length, 1);
});

test("a later size change before any touch fits again", () => {
  const t = make();
  t.at(0).size(1000, 600).at(200).poll();
  t.at(5000).size(1400, 900).at(5100).poll();
  assert.deepEqual(t.fits, [{ width: 1000, height: 600 }]);
  t.at(5150).poll();
  assert.deepEqual(t.fits, [
    { width: 1000, height: 600 },
    { width: 1400, height: 900 },
  ]);
});

test("after a touch no size change fits", () => {
  const t = make();
  t.at(0).size(1000, 600).at(200).poll();
  t.touch();
  t.at(5000).size(1400, 900).at(6000).poll();
  assert.equal(t.fits.length, 1);
});

test("a touch before the first fit means no fit at all", () => {
  const t = make();
  t.at(0).size(1000, 600).at(50).touch();
  t.at(200).poll();
  t.at(300).size(1200, 700).at(1000).poll();
  assert.deepEqual(t.fits, []);
});

test("a window resized back to the fitted size does not fit twice", () => {
  const t = make();
  t.at(0).size(1000, 600).at(200).poll();
  t.at(1000).size(1400, 900).at(1050).size(1000, 600).at(1300).poll();
  assert.equal(t.fits.length, 1);
});
