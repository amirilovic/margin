import test from "node:test";
import assert from "node:assert/strict";
import { Model } from "./model.js";
import { readFileSync } from "node:fs";
import { applyEdit, parseDoc, cellEdit, formatCell, styleOf } from "./doc.js";

const PAGE1 = `  <diagram id="p1" name="Page-1">
    <mxGraphModel dx="800" dy="600" grid="1" gridSize="10">
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
        <mxCell id="a" value="Hello é" style="rounded=1;" vertex="1" parent="1">
          <mxGeometry x="120" y="120" width="160" height="60" as="geometry" />
        </mxCell>
        <object label="Wrapped" id="w" tags="x">
          <mxCell style="ellipse;" vertex="1" parent="1">
            <mxGeometry x="400" y="120" width="120" height="80" as="geometry" />
          </mxCell>
        </object>
        <mxCell id="e" edge="1" source="a" target="w" parent="1">
          <mxGeometry relative="1" as="geometry" />
        </mxCell>
      </root>
    </mxGraphModel>
  </diagram>
`;
const PAGE2 = `  <diagram id="p2" name="Second">
    <mxGraphModel dx="1" dy="1">
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
      </root>
    </mxGraphModel>
  </diagram>
`;
const FILE = `<mxfile host="Electron" modified="2026-01-01" version="1.0">\n${PAGE1}${PAGE2}</mxfile>\n`;
const SMALL = `<mxCell id="a" value="Hi" style="rounded=1;" vertex="1" parent="1"><mxGeometry x="1" y="2" width="3" height="4" as="geometry"/></mxCell>`;

const byteAt = (text, index) => new TextEncoder().encode(text.slice(0, index)).length;
const post = (effects) => effects.filter((e) => e.kind === "post").map((e) => e.message);

function opened(text = FILE) {
  const model = new Model();
  const effects = model.init(text, 1);
  assert.equal(effects[0].kind, "load");
  return model;
}

// What Margin does with a replace: apply it, and say `changed`.
function accept(model, message) {
  const next = applyEdit(model.text, [message.range[0], message.range[1], message.text]);
  const effects = model.changed([{ range: message.range, text: message.text }], message.version ?? message.base + 1);
  assert.equal(model.text, next);
  return effects;
}

test("a changed cell is written over its own bytes and nothing else", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  const doc = parseDoc(FILE);
  const cell = doc.pages[0].graph.cells.find((c) => c.id === "a");
  const bytes = new TextEncoder();
  assert.equal(message.t, "replace");
  assert.equal(message.base, 1);
  assert.deepEqual(message.range, [bytes.encode(FILE.slice(0, cell.start)).length, bytes.encode(FILE.slice(0, cell.end)).length]);
  assert.equal(
    message.text,
    `<mxCell id="a" value="Hi" style="rounded=1;" vertex="1" parent="1">\n          <mxGeometry x="1" y="2" width="3" height="4" as="geometry" />\n        </mxCell>`,
  );
  const next = applyEdit(FILE, [message.range[0], message.range[1], message.text]);
  assert.equal(next.slice(0, cell.start), FILE.slice(0, cell.start));
  assert.equal(next.slice(next.length - (FILE.length - cell.end)), FILE.slice(cell.end));
});

test("a changed wrapped cell replaces its object element", () => {
  const model = opened();
  const [message] = post(
    model.localEdit("p1", { xml: { w: `<object label="New" id="w" tags="x"><mxCell style="ellipse;" vertex="1" parent="1"><mxGeometry x="1" y="1" width="2" height="2" as="geometry"/></mxCell></object>` }, order: ["0", "1", "a", "w", "e"] }),
  );
  const next = applyEdit(FILE, [message.range[0], message.range[1], message.text]);
  assert.ok(next.includes(`<object label="New" id="w" tags="x">\n          <mxCell style="ellipse;" vertex="1" parent="1">`));
  assert.ok(next.includes('<mxCell id="a" value="Hello é"'));
  assert.equal(next.includes("Wrapped"), false);
});

test("a new cell goes into the root in the file's indentation, and the other page stays", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { xml: { n: `<mxCell id="n" value="N" vertex="1" parent="1"><mxGeometry x="0" y="0" width="1" height="1" as="geometry"/></mxCell>` }, order: ["0", "1", "a", "w", "e", "n"] }));
  const next = applyEdit(FILE, [message.range[0], message.range[1], message.text]);
  assert.ok(next.includes(`        </mxCell>\n        <mxCell id="n" value="N" vertex="1" parent="1">\n          <mxGeometry x="0" y="0" width="1" height="1" as="geometry" />\n        </mxCell>\n      </root>`));
  assert.equal(next.slice(next.indexOf(PAGE2)), FILE.slice(FILE.indexOf(PAGE2)));
  assert.equal(next.slice(0, next.indexOf("<root>")), FILE.slice(0, FILE.indexOf("<root>")));
});

test("a deleted cell goes with its line", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { removed: ["w", "e"], order: ["0", "1", "a"] }));
  const next = applyEdit(FILE, [message.range[0], message.range[1], message.text]);
  const lines = FILE.split("\n");
  const expected = [...lines.slice(0, 9), ...lines.slice(17)].join("\n");
  assert.equal(next, expected);
});

test("a deleted middle cell leaves the others byte for byte", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { removed: ["w"], order: ["0", "1", "a", "e"] }));
  const next = applyEdit(FILE, [message.range[0], message.range[1], message.text]);
  assert.equal(next.includes('id="w"'), false);
  assert.ok(next.includes('        </mxCell>\n        <mxCell id="e" edge="1"'));
  assert.equal(next.length, FILE.length - FILE.split("\n").slice(9, 14).join("\n").length - 1);
});

test("a file on one line gets compact cells", () => {
  const one = `<mxfile><diagram id="p" name="P"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>`;
  const model = opened(one);
  const [message] = post(model.localEdit("p", { xml: { a: SMALL }, order: ["0", "1", "a"] }));
  const next = applyEdit(one, [message.range[0], message.range[1], message.text]);
  assert.equal(next, one.replace('<mxCell id="1" parent="0"/>', `<mxCell id="1" parent="0"/>${SMALL}`));
});

test("CRLF line ends stay", () => {
  const crlf = FILE.replace(/\n/g, "\r\n");
  const model = opened(crlf);
  const [message] = post(model.localEdit("p1", { xml: { n: SMALL }, order: ["0", "1", "a", "w", "e", "n"] }));
  assert.ok(message.text.includes("\r\n"));
  assert.equal(message.text.replace(/\r\n/g, "").includes("\n"), false);
});

test("a compressed diagram is written whole, in its own element", () => {
  const compressed = `<mxfile host="x"><diagram id="c" name="Page-1">jZLBDoMgDIafhjtgdvO8bR6WJdt5MqIQgdTAyHx7qzCWkbjx0L9fv7ZtDZc9uZlOBj0MoGO95gCO1MuVMDgtnNq5xskHX2xQnuk41VFNrGfQ4pqEvq5q32M8R4hdmvi7bkB7kkQzxwP8i/7dHnmLkKtpq1BNuf2dnDRAn8dLAA==</diagram></mxfile>`;
  const model = opened(compressed);
  assert.equal(model.isCompressed("c"), true);
  const [message] = post(model.localEdit("c", { whole: "NEWCONTENT" }));
  const next = applyEdit(compressed, [message.range[0], message.range[1], message.text]);
  assert.equal(next, compressed.replace(/>jZ[^<]*</, ">NEWCONTENT<"));
});

test("an empty file gets a complete file with the first edit", () => {
  const model = new Model();
  const effects = model.init("", 0);
  assert.deepEqual(effects, [{ kind: "load", text: "", empty: true }]);
  const [message] = post(model.localEdit("p1", { full: "<mxfile>\n  <diagram id=\"d\" name=\"Page-1\"/>\n</mxfile>\n" }));
  assert.deepEqual(message.range, [0, 0]);
  assert.equal(message.base, 0);
  assert.ok(message.text.startsWith("<mxfile>"));
});

test("a file that is not well formed shows an error with its line and changes nothing", () => {
  const model = new Model();
  const effects = model.init(`<mxfile>\n<diagram>\n</mxfile>`, 1);
  assert.equal(effects.length, 1);
  assert.equal(effects[0].kind, "error");
  assert.equal(effects[0].line, 3);
  assert.match(effects[0].message, /does not match/);
  assert.deepEqual(post(effects), []);
  const other = new Model().init(`<html><body/></html>`, 1);
  assert.equal(other[0].kind, "error");
  assert.match(other[0].message, /not <mxfile> or <mxGraphModel>/);
});

test("opening, and view changes, send nothing", () => {
  const model = new Model();
  assert.deepEqual(post(model.init(FILE, 1)), []);
  assert.equal(model.text, FILE);
});

test("the agent changes a cell: the live diagram gets that page, minus the cells the person holds", () => {
  const model = opened();
  const edit = [FILE.indexOf('value="Hello'), FILE.indexOf('value="Hello') + 'value="Hello é"'.length, 'value="Bye"'];
  const bytes = new TextEncoder();
  const range = [bytes.encode(FILE.slice(0, edit[0])).length, bytes.encode(FILE.slice(0, edit[1])).length];
  const effects = model.changed([{ range, text: edit[2] }], 2);
  assert.equal(effects.length, 1);
  assert.equal(effects[0].kind, "apply");
  assert.equal(effects[0].page, 0);
  assert.ok(effects[0].xml.startsWith("<mxGraphModel") && effects[0].xml.includes('value="Bye"'));
  assert.deepEqual(effects[0].skip, []);
});

test("a change during a gesture waits until it ends", () => {
  const model = opened();
  model.startGesture();
  const at = byteAt(FILE, FILE.indexOf('value="Hello'));
  const effects = model.changed([{ range: [at, at], text: 'x="1" ' }], 2);
  assert.deepEqual(effects, []);
  assert.equal(model.text.includes('x="1" value="Hello'), true);
  const done = model.endGesture();
  assert.equal(done.length, 1);
  assert.equal(done[0].kind, "apply");
});

test("S4: the person's move and the agent's change both end up in the file", () => {
  const model = opened();
  model.startGesture();
  // The agent changes the label of w while the person drags a.
  const at = byteAt(FILE, FILE.indexOf('label="Wrapped"'));
  const agent = { range: [at, at + 'label="Wrapped"'.length], text: 'label="Agent"' };
  assert.deepEqual(model.changed([agent], 2), []);
  // The drag ends: one replace against the current text and version.
  const moved = SMALL.replace('value="Hi"', 'value="Hello é"').replace('x="1"', 'x="500"');
  const effects = model.localEdit("p1", { xml: { a: moved }, order: ["0", "1", "a", "w", "e"] });
  const [message] = post(effects);
  assert.equal(message.base, 2);
  const settled = model.endGesture();
  // The live diagram gets the agent's cell and keeps the person's.
  assert.equal(settled[0].kind, "apply");
  assert.deepEqual(settled[0].skip, ["a"]);
  const final = applyEdit(model.text, [message.range[0], message.range[1], message.text]);
  assert.ok(final.includes('label="Agent"'));
  assert.ok(final.includes('x="500"'));
  assert.ok(final.includes(FILE.slice(FILE.indexOf('<mxCell id="e"'), FILE.indexOf("</root>"))));
  accept(model, message);
  assert.equal(model.text, final);
  assert.equal(model.inflight, null);
});

test("S4: a replace refused with rebase is sent again against the new text with the same cell", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  // The agent's change reached the core first, so the replace is refused.
  const agentText = FILE.replace('label="Wrapped"', 'label="Agent"');
  assert.deepEqual(post(model.changed([{ range: [0, 0], text: "" }], 2)), []);
  const effects = model.rebase(agentText, 3);
  const [again] = post(effects);
  assert.equal(again.base, 3);
  assert.ok(message);
  const next = applyEdit(agentText, [again.range[0], again.range[1], again.text]);
  assert.ok(next.includes('value="Hi"'));
  assert.ok(next.includes('label="Agent"'));
  const apply = effects.find((e) => e.kind === "apply");
  assert.ok(apply);
  assert.deepEqual(apply.skip, ["a"]);
});

test("S4: when both changed the same cell the person's version wins for that cell only", () => {
  const model = opened();
  const [first] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  const agentText = FILE.replace('value="Hello é"', 'value="Agent" ').replace('label="Wrapped"', 'label="Agent"');
  const [again] = post(model.rebase(agentText, 2));
  const next = applyEdit(agentText, [again.range[0], again.range[1], again.text]);
  assert.ok(next.includes('value="Hi"'));
  assert.equal(next.includes('value="Agent"'), false);
  assert.ok(next.includes('label="Agent"'));
  assert.ok(first);
});

test("S4: a second edit of the same cell made during a refused replace wins over the first", () => {
  const model = opened();
  post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  const newer = SMALL.replace('value="Hi"', 'value="Newer"');
  assert.deepEqual(post(model.localEdit("p1", { xml: { a: newer }, order: ["0", "1", "a", "w", "e"] })), []);
  const agentText = FILE.replace('label="Wrapped"', 'label="Agent"');
  const [again] = post(model.rebase(agentText, 3));
  const next = applyEdit(agentText, [again.range[0], again.range[1], again.text]);
  assert.ok(next.includes('value="Newer"'));
  assert.equal(next.includes('value="Hi"'), false);
});

test("edits made while one is in flight wait and are sent after it, one per cell state", () => {
  const model = opened();
  const [first] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  assert.deepEqual(post(model.localEdit("p1", { removed: ["e"], order: ["0", "1", "a", "w"] })), []);
  const effects = accept(model, first);
  const [second] = post(effects);
  assert.equal(second.base, first.base + 1);
  const next = applyEdit(model.text, [second.range[0], second.range[1], second.text]);
  assert.equal(next.includes('id="e"'), false);
  assert.ok(next.includes('value="Hi"'));
});

test("another program changes a compressed file: the whole diagram is loaded again", () => {
  const compressed = `<mxfile><diagram id="c" name="P">AAAA</diagram></mxfile>`;
  const model = opened(compressed);
  const effects = model.changed([{ range: [compressed.indexOf("AAAA"), compressed.indexOf("AAAA") + 4], text: "BBBB" }], 2);
  assert.equal(effects[0].kind, "load");
});

test("a new page in the file loads the diagram again, keeping nothing of the old one", () => {
  const model = opened();
  const at = FILE.indexOf("</mxfile>");
  const effects = model.changed([{ range: [at, at], text: `<diagram id="p3" name="Third"><mxGraphModel><root><mxCell id="0"/></root></mxGraphModel></diagram>\n` }], 2);
  assert.equal(effects[0].kind, "load");
});

test("cellEdit puts an agent's added cell after its neighbour when the person adds one too", () => {
  const agent = FILE.replace('        <mxCell id="e" edge', '        <mxCell id="z" parent="1" vertex="1"/>\n        <mxCell id="e" edge');
  const doc = parseDoc(agent);
  const edit = cellEdit(agent, doc.pages[0], { xml: { n: SMALL.replace('id="a"', 'id="n"') }, order: ["0", "1", "a", "w", "e", "n"] });
  const next = applyEdit(agent, [new TextEncoder().encode(agent.slice(0, edit[0])).length, new TextEncoder().encode(agent.slice(0, edit[1])).length, edit[2]]);
  assert.ok(next.includes('id="z"'));
  assert.ok(next.indexOf('id="z"') < next.indexOf('id="e"'));
  assert.ok(next.indexOf('id="n"') > next.indexOf('id="e"'));
});

test("sending a cell to the back moves its bytes in the root", () => {
  const doc = parseDoc(FILE);
  const edit = cellEdit(FILE, doc.pages[0], { order: ["0", "1", "w", "a", "e"] });
  const next = FILE.slice(0, edit[0]) + edit[2] + FILE.slice(edit[1]);
  assert.ok(next.indexOf('id="w"') < next.indexOf('id="a"'));
  assert.equal(next.length, FILE.length);
});

test("formatCell follows the file", () => {
  const doc = parseDoc(FILE);
  const style = styleOf(FILE, doc.pages[0].graph);
  assert.equal(style.selfClose, " />");
  assert.equal(style.indent, "        ");
  assert.equal(style.unit, "  ");
  assert.equal(formatCell(`<a b="1"><c/></a>`, style), `<a b="1">\n          <c />\n        </a>`);
});

test("a bare mxGraphModel file is one page", () => {
  const bare = `<mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel>`;
  const model = opened(bare);
  const [message] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a"] }));
  assert.ok(applyEdit(bare, [message.range[0], message.range[1], message.text]).includes('id="a"'));
});

const edited = (model, [message]) => applyEdit(model.text, [message.range[0], message.range[1], message.text]);

test("a renamed page changes its name attribute and nothing else", () => {
  const model = opened();
  const next = edited(model, post(model.localPages([{ id: "p1", name: "Renamed" }, { id: "p2", name: "Second" }])));
  assert.equal(next, FILE.replace('name="Page-1"', 'name="Renamed"'));
});

test("a moved page swaps the two diagram elements byte for byte", () => {
  const model = opened();
  const next = edited(model, post(model.localPages([{ id: "p2", name: "Second" }, { id: "p1", name: "Page-1" }])));
  assert.equal(next, `<mxfile host="Electron" modified="2026-01-01" version="1.0">\n${PAGE2}${PAGE1}</mxfile>\n`.replace(`</diagram>\n  <diagram id="p1"`, `</diagram>\n  <diagram id="p1"`));
});

test("a removed page goes with its line", () => {
  const model = opened();
  const next = edited(model, post(model.localPages([{ id: "p1", name: "Page-1" }])));
  assert.equal(next, `<mxfile host="Electron" modified="2026-01-01" version="1.0">\n${PAGE1}</mxfile>\n`);
});

test("an added page is written in the file's style after the others", () => {
  const model = opened();
  const content = `<mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel>`;
  const next = edited(model, post(model.localPages([{ id: "p1", name: "Page-1" }, { id: "p2", name: "Second" }, { id: "p3", name: "Page-3", content }])));
  assert.equal(next.slice(0, FILE.indexOf("</mxfile>") - 1), FILE.slice(0, FILE.indexOf("</mxfile>") - 1));
  assert.ok(next.includes(`  <diagram id="p3" name="Page-3">\n    <mxGraphModel>\n      <root>\n        <mxCell id="0" />`));
  const doc = parseDoc(next);
  assert.deepEqual(doc.pages.map((p) => p.id), ["p1", "p2", "p3"]);
});

test("a theme change sends nothing and leaves the text alone", () => {
  const model = opened();
  const effects = model.theme({ mode: "dark", vars: { "bg-editor": "#111" } });
  assert.deepEqual(post(effects), []);
  assert.equal(effects[0].dark, true);
  assert.equal(model.text, FILE);
  assert.equal(model.inflight, null);
});

test("view changes send nothing: an edit with no cell changes is no edit", () => {
  const model = opened();
  assert.deepEqual(post(model.localEdit("p1", { xml: {}, removed: [], order: ["0", "1", "a", "w", "e"] })), []);
});

test("Margin may answer a replace with a smaller change: that is still the echo", () => {
  const model = opened();
  const [message] = post(model.localEdit("p1", { xml: { a: SMALL }, order: ["0", "1", "a", "w", "e"] }));
  const old = new TextDecoder().decode(new TextEncoder().encode(FILE).slice(message.range[0], message.range[1]));
  let p = 0;
  while (p < old.length && p < message.text.length && old[p] === message.text[p]) p++;
  const smaller = { range: [message.range[0] + p, message.range[1]], text: message.text.slice(p) };
  assert.deepEqual(post(model.changed([smaller], 2)), []);
  assert.equal(model.inflight, null);
  // A second edit goes out at once.
  const [next] = post(model.localEdit("p1", { removed: ["e"], order: ["0", "1", "a", "w"] }));
  assert.equal(next.base, 2);
});

// The file the "+" menu creates (templates/diagram.drawio), as it is on disk.
const TEMPLATE = readFileSync(new URL("../templates/diagram.drawio", import.meta.url), "utf8");
const EMPTY_CELLS = `<mxCell id="a" value="Hi" style="rounded=1;" vertex="1" parent="1"><mxGeometry x="1" y="2" width="3" height="4" as="geometry"/></mxCell>`;

test("the template has one empty page and opening it sends nothing (S2, S4)", () => {
  const doc = parseDoc(TEMPLATE);
  assert.equal(doc.pages.length, 1);
  assert.equal(doc.pages[0].name, "Page-1");
  assert.deepEqual(doc.pages[0].graph.cells.map((c) => c.id), ["0", "1"]);
  const model = new Model();
  const effects = model.init(TEMPLATE, 1);
  assert.deepEqual(effects, [{ kind: "load", text: TEMPLATE }]);
  assert.deepEqual(post(model.localEdit("page-1", { xml: {}, order: ["0", "1"] })), []);
});

test("the first cell drawn in the template is one replace and the file reads back with it (S4)", () => {
  const model = opened(TEMPLATE);
  const messages = post(model.localEdit("page-1", { xml: { a: EMPTY_CELLS }, order: ["0", "1", "a"] }));
  assert.equal(messages.length, 1);
  const next = applyEdit(TEMPLATE, [messages[0].range[0], messages[0].range[1], messages[0].text]);
  const doc = parseDoc(next);
  assert.deepEqual(doc.pages[0].graph.cells.map((c) => c.id), ["0", "1", "a"]);
  assert.equal(next.slice(0, next.indexOf("<root>")), TEMPLATE.slice(0, TEMPLATE.indexOf("<root>")));
});

test("an edit from outside on the template text reaches the diagram (S5)", () => {
  const model = opened(TEMPLATE);
  const at = byteAt(TEMPLATE, TEMPLATE.indexOf("</root>"));
  const effects = model.changed([{ range: [at, at], text: EMPTY_CELLS }], 2);
  assert.ok(effects.some((e) => e.kind === "apply" || e.kind === "load"));
  assert.deepEqual(parseDoc(model.text).pages[0].graph.cells.map((c) => c.id), ["0", "1", "a"]);
  assert.deepEqual(post(effects), []);
});
