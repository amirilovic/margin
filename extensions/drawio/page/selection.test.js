import assert from "node:assert/strict";
import { test } from "node:test";
import { Reporter, describe, shorten } from "./selection.js";

const page = { id: "p1", name: "Page-1" };
const box = (id, label = "") => ({ id, label, edge: false });
const edge = (id, label = "") => ({ id, label, edge: true });

test("one cell is named by its label, else Shape or Connector", () => {
  assert.equal(describe([box("2", "  Server\nmore")], page, "a.drawio").label, "Server");
  assert.equal(describe([box("2")], page, "a.drawio").label, "Shape");
  assert.equal(describe([edge("3")], page, "a.drawio").label, "Connector");
});

test("the address names the page and the cells", () => {
  const d = describe([box("2", "Server")], page, "a.drawio");
  assert.equal(d.address, "page=p1 cells=2");
  assert.equal(
    d.about,
    'The person selected Server in a.drawio, in the diagram editor: on the page with id p1 ("Page-1"), the mxCell elements with id 2. Only these are selected.',
  );
});

test("several cells say how many and list the ids in the order given", () => {
  const d = describe([box("2"), edge("4"), box("7")], page, "a.drawio");
  assert.equal(d.label, "3 shapes");
  assert.equal(d.address, "page=p1 cells=2,4,7");
  assert.match(d.about, /the mxCell elements with id 2, 4, 7\. Only these/);
});

test("a long label is cut at 40 characters", () => {
  assert.equal(shorten("y".repeat(50)), "y".repeat(40) + "…");
  assert.equal(describe([box("2", "y".repeat(50))], page, "f").label, "y".repeat(40) + "…");
});

test("nothing selected gives the clear message once", () => {
  const r = new Reporter();
  assert.equal(describe([], page, "f"), null);
  assert.deepEqual(r.next(describe([], page, "f")), { t: "selection", range: null, label: "" });
  assert.equal(r.next(null), null);
});

test("the reporter posts only a real change and never a range", () => {
  const r = new Reporter();
  const m = r.next(describe([box("2", "A")], page, "f"));
  assert.equal(m.address, "page=p1 cells=2");
  assert.equal("range" in m, false);
  assert.equal(r.next(describe([box("2", "A")], page, "f")), null);
  assert.equal(r.next(describe([box("2", "A"), box("3")], page, "f")).label, "2 shapes");
});

test("switching the page changes the address, and a page with nothing selected clears", () => {
  const r = new Reporter();
  r.next(describe([box("2", "A")], page, "f"));
  const other = { id: "p2", name: "Second" };
  assert.equal(r.next(describe([box("2", "A")], other, "f")).address, "page=p2 cells=2");
  assert.deepEqual(r.next(describe([], other, "f")), { t: "selection", range: null, label: "" });
});

test("reset makes the next report post again", () => {
  const r = new Reporter();
  r.next(null);
  r.reset();
  assert.notEqual(r.next(null), null);
});
