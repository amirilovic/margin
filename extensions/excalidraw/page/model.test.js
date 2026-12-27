import assert from "node:assert/strict";
import { test } from "node:test";
import { Model, applyEditBytes, newFileText, parse } from "./model.js";
import { decode, encode } from "./scan.js";
import { readFileSync } from "node:fs";

const base = (id, extra = {}) => ({
  id,
  type: "rectangle",
  x: 0,
  y: 0,
  width: 100,
  height: 50,
  angle: 0,
  strokeColor: "#1e1e1e",
  isDeleted: false,
  version: 1,
  versionNonce: 1,
  ...extra,
});

function file(elements, { indent = 2, eol = "\n", tail = "", files = {}, source = "https://excalidraw.com" } = {}) {
  const text = JSON.stringify(
    { type: "excalidraw", version: 2, source, elements, appState: { gridSize: null, viewBackgroundColor: "#ffffff" }, files },
    null,
    indent || undefined,
  );
  return text.replaceAll("\n", eol) + tail;
}

const touch = (e, patch) => ({ ...e, ...patch, version: e.version + 1, versionNonce: e.versionNonce + 100 });

// A page: a model and the text Margin holds. `send` plays Margin: it applies a `replace` and
// answers with `changed`, or with `rebase` when the base is stale.
function page(text, version = 1) {
  const model = new Model();
  let scene;
  const state = { text, version, posts: [] };
  const effects = model.init(text, version);
  const load = effects.find((e) => e.kind === "load");
  scene = { elements: load ? load.elements : [], files: load ? load.files : {} };
  // Excalidraw reports the scene once after it loaded it.
  model.update(scene, false);
  const api = {
    model,
    state,
    get scene() {
      return scene;
    },
    set scene(s) {
      scene = s;
    },
    effects,
    // The person did something: the scene is now `elements`.
    act(elements, gesture = false) {
      scene = { ...scene, elements };
      return api.run(model.update(scene, gesture));
    },
    run(effects) {
      const posts = [];
      for (const e of effects) {
        if (e.kind === "post") posts.push(e.message);
        if (e.kind === "scene") scene = { ...scene, elements: e.elements };
        if (e.kind === "load") scene = { elements: e.elements, files: e.files };
      }
      state.posts.push(...posts);
      return posts;
    },
    // Margin takes a replace.
    accept(message) {
      assert.equal(message.t, "replace");
      assert.equal(message.base, state.version);
      state.text = decode(applyEditBytes(encode(state.text), [message.range[0], message.range[1], message.text]));
      state.version += 1;
      return api.run(model.changed([{ range: message.range, text: message.text }], state.version, scene));
    },
    // Someone else changes the text (the agent, undo, another program).
    other(start, end, text) {
      const bytes = applyEditBytes(encode(state.text), [start, end, text]);
      state.text = decode(bytes);
      state.version += 1;
      return api.run(model.changed([{ range: [start, end], text }], state.version, scene));
    },
  };
  return api;
}

const byteIndex = (text, needle) => encode(text.slice(0, text.indexOf(needle))).length;

test("a file opens and a view change sends nothing (S5)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  assert.equal(p.scene.elements.length, 2);
  assert.deepEqual(p.act(p.scene.elements), []);
  assert.deepEqual(p.act(p.scene.elements, false), []);
  assert.equal(p.state.text, text);
});

test("one element moved is one replace with only its bytes (S2, S6)", () => {
  const text = file([base("a"), base("b"), base("c")]);
  const p = page(text);
  const [a, b, c] = p.scene.elements;
  const posts = p.act([a, touch(b, { x: 40 }), c]);
  assert.equal(posts.length, 1);
  const [post] = posts;
  assert.equal(post.range[0], byteIndex(text, '{\n      "id": "b"'));
  assert.equal(post.range[1], byteIndex(text, '    {\n      "id": "c"') - ",\n".length);
  assert.ok(post.text.startsWith('{\n      "id": "b"'));
  assert.ok(post.text.includes('"x": 40'));
  p.accept(post);
  const want = file([base("a"), touch(base("b"), { x: 40 }), base("c")]);
  assert.equal(p.state.text, want);
  assert.equal(p.state.text.includes("source\": \"https://excalidraw.com\""), true);
});

test("after the echo the next action is sent against the new version", () => {
  const p = page(file([base("a"), base("b")]));
  const [a, b] = p.scene.elements;
  const [post] = p.act([touch(a, { x: 1 }), b]);
  // A second action before Margin answers waits.
  assert.deepEqual(p.act([touch(a, { x: 1 }), touch(b, { y: 9 })]), []);
  const next = p.accept(post);
  assert.equal(next.length, 1);
  p.accept(next[0]);
  assert.equal(p.state.text, file([touch(base("a"), { x: 1 }), touch(base("b"), { y: 9 })]));
});

test("a drawn element is added after its neighbour in the file's indent (S6)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([a, b, base("c", { x: 7 })]);
  p.accept(post);
  assert.equal(p.state.text, file([base("a"), base("b"), base("c", { x: 7 })]));
  // The range starts at the end of the last element: nothing before it moves.
  assert.equal(post.range[0], post.range[1]);
});

test("a new element goes into the middle where the scene has it", () => {
  const p = page(file([base("a"), base("c")]));
  const [a, c] = p.scene.elements;
  p.accept(p.act([a, base("b"), c])[0]);
  assert.equal(p.state.text, file([base("a"), base("b"), base("c")]));
});

test("a deleted element is removed with its comma, as Excalidraw's save does (S6)", () => {
  for (const gone of ["a", "b", "c"]) {
    const ids = ["a", "b", "c"];
    const p = page(file(ids.map((id) => base(id))));
    const next = p.scene.elements.map((e) => (e.id === gone ? touch(e, { isDeleted: true }) : e));
    p.accept(p.act(next)[0]);
    assert.equal(p.state.text, file(ids.filter((id) => id !== gone).map((id) => base(id))), gone);
  }
});

test("deleting two neighbours and everything", () => {
  const p = page(file([base("a"), base("b"), base("c")]));
  const del = (e) => touch(e, { isDeleted: true });
  const [a, b, c] = p.scene.elements;
  p.accept(p.act([a, del(b), del(c)])[0]);
  assert.equal(p.state.text, file([base("a")]));
  p.accept(p.act([del(a), del(b), del(c)])[0]);
  assert.equal(p.state.text, file([]));
  // An element drawn into the empty list.
  p.accept(p.act([del(a), del(b), del(c), base("d")])[0]);
  assert.equal(p.state.text, file([base("d")]));
});

test("a minified file keeps its style (S6)", () => {
  const text = file([base("a"), base("b")], { indent: 0 });
  assert.ok(!text.includes("\n"));
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([a, touch(b, { x: 3 }), base("c")]);
  p.accept(post);
  assert.equal(p.state.text, file([base("a"), touch(base("b"), { x: 3 }), base("c")], { indent: 0 }));
  assert.ok(!post.text.includes(" "));
});

test("a four space file with CRLF line ends keeps both (S5, S6)", () => {
  const opts = { indent: 4, eol: "\r\n", tail: "\r\n" };
  const text = file([base("a"), base("b")], opts);
  const p = page(text);
  assert.equal(p.act(p.scene.elements).length, 0);
  const [a, b] = p.scene.elements;
  p.accept(p.act([a, touch(b, { x: 5 }), base("c")])[0]);
  assert.equal(p.state.text, file([base("a"), touch(base("b"), { x: 5 }), base("c")], opts));
});

test("no final newline and non-ASCII text keep their bytes", () => {
  const text = file([base("a", { text: "naïve 日本 🎨" }), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  p.accept(p.act([a, touch(b, { x: 2 })])[0]);
  assert.equal(p.state.text, file([base("a", { text: "naïve 日本 🎨" }), touch(base("b"), { x: 2 })]));
  assert.ok(!p.state.text.endsWith("\n"));
});

test("an element that moved changes only its own bytes, and the byte range is in UTF-8", () => {
  const text = file([base("a", { text: "日本語" }), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([a, touch(b, { x: 1 })]);
  const at = text.indexOf('{\n      "id": "b"');
  assert.equal(post.range[0], encode(text.slice(0, at)).length);
  assert.notEqual(post.range[0], at, "the offset counts bytes, not characters");
});

test("the file's source, version and appState never change (S6)", () => {
  const text = file([base("a")], { source: "https://excalidraw.com" });
  const p = page(text);
  p.accept(p.act([touch(p.scene.elements[0], { x: 9 }), base("n")])[0]);
  const parsed = JSON.parse(p.state.text);
  assert.equal(parsed.source, "https://excalidraw.com");
  assert.equal(parsed.version, 2);
  assert.deepEqual(parsed.appState, { gridSize: null, viewBackgroundColor: "#ffffff" });
});

test("a reordered scene rewrites the elements list in the new order", () => {
  const p = page(file([base("a"), base("b"), base("c")]));
  const [a, b, c] = p.scene.elements;
  p.accept(p.act([touch(c, { index: "x" }), a, b])[0]);
  assert.deepEqual(
    JSON.parse(p.state.text).elements.map((e) => e.id),
    ["c", "a", "b"],
  );
});

test("an image adds its file entry once (S5)", () => {
  const p = page(file([base("a")]));
  p.scene = { ...p.scene, files: { f1: { id: "f1", mimeType: "image/png", dataURL: "data:image/png;base64,AAAA", created: 1 } } };
  const img = base("i", { type: "image", fileId: "f1", status: "saved" });
  p.accept(p.act([p.scene.elements[0], img])[0]);
  const parsed = JSON.parse(p.state.text);
  assert.deepEqual(Object.keys(parsed.files), ["f1"]);
  assert.equal(parsed.elements.length, 2);
  // Another edit does not add it again.
  p.accept(p.act([p.scene.elements[0], touch(img, { x: 4 })])[0]);
  assert.deepEqual(Object.keys(JSON.parse(p.state.text).files), ["f1"]);
  assert.ok(p.state.text.includes('"f1": {'));
});

test("a file with an embedded image opens and saves unchanged (S5)", () => {
  const files = { f1: { id: "f1", mimeType: "image/png", dataURL: "data:image/png;base64,iVBORw0KGgo=", created: 5 } };
  const text = file([base("i", { type: "image", fileId: "f1" })], { files });
  const p = page(text);
  assert.deepEqual(Object.keys(p.scene.files), ["f1"]);
  assert.deepEqual(p.act(p.scene.elements), []);
});

// The smallest edit that turns `before` into `after`, as Margin reports it: a byte range of
// `before` and the new text.
function edit(before, after) {
  let s = 0;
  while (s < before.length && s < after.length && before[s] === after[s]) s++;
  let e = 0;
  while (e < before.length - s && e < after.length - s && before[before.length - 1 - e] === after[after.length - 1 - e]) e++;
  return { range: [encode(before.slice(0, s)).length, encode(before.slice(0, before.length - e)).length], text: after.slice(s, after.length - e) };
}

test("the agent's change inside one element updates only that element (S3)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const before = p.scene.elements;
  const edited = file([base("a"), touch(base("b"), { x: 250 })]);
  const change = edit(text, edited);
  assert.ok(change.range[0] > text.indexOf('"id": "b"'), "the change is inside b");
  p.state.text = edited;
  p.state.version = 2;
  const effects = p.run(p.model.changed([change], 2, p.scene));
  assert.equal(effects.length, 0);
  assert.equal(p.scene.elements[0], before[0], "the other element is the same object");
  assert.equal(p.scene.elements[1].x, 250);
  assert.equal(p.scene.elements.length, 2);
});

test("an undo from Margin puts the scene back (S2)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([a, touch(b, { x: 40 })]);
  p.accept(post);
  assert.equal(p.scene.elements[1].x, 40);
  // Undo: Margin changes the text back and says so.
  p.other(post.range[0], post.range[0] + encode(post.text).length, decode(encode(text).slice(post.range[0], post.range[1])));
  assert.equal(p.state.text, text);
  assert.equal(p.scene.elements[1].x, 0);
  assert.equal(p.scene.elements[1].version, 1);
  // The scene matches the text, so nothing more is sent.
  assert.deepEqual(p.act(p.scene.elements), []);
});

test("an undo that brings back a deleted element puts it in the scene", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([a, touch(b, { isDeleted: true })]);
  p.accept(post);
  const back = [post.range[0], post.range[0] + encode(post.text).length];
  p.other(back[0], back[1], decode(encode(text).slice(post.range[0], post.range[1])));
  assert.equal(p.state.text, text);
  assert.deepEqual(
    p.scene.elements.filter((e) => !e.isDeleted).map((e) => e.id),
    ["a", "b"],
  );
});

test("the agent removes an element and adds one (S3)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const next = file([base("b"), base("z", { x: 5 })]);
  p.other(0, encode(text).length, next);
  assert.deepEqual(
    p.scene.elements.map((e) => e.id),
    ["b", "z"],
  );
});

test("a change that arrives during a gesture is held until it ends (S4)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  // The person starts dragging a.
  p.act([touch(a, { x: 10 }), b], true);
  const agent = file([base("a"), touch(base("b"), { y: 77 })]);
  p.other(0, encode(text).length, agent);
  assert.equal(p.scene.elements[1].y, 0, "held");
  // The drag ends: the agent's change shows and the person's move is sent against the new text.
  const posts = p.act(p.scene.elements, false);
  assert.equal(p.scene.elements[1].y, 77);
  assert.equal(posts.length, 1);
  p.accept(posts[0]);
  const want = file([touch(base("a"), { x: 10 }), touch(base("b"), { y: 77 })]);
  assert.equal(p.state.text, want);
});

test("a refused replace is sent again against the new text (S4)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([touch(a, { x: 10 }), b]);
  // The agent's change got in first: Margin applies it and refuses the page's replace.
  const agent = file([base("a"), touch(base("b"), { y: 5 })]);
  const bytes = applyEditBytes(encode(text), [0, encode(text).length, agent]);
  p.state.text = decode(bytes);
  p.state.version = 2;
  p.run(p.model.changed([{ range: [0, encode(text).length], text: agent }], 2, p.scene));
  assert.equal(p.scene.elements[1].y, 5);
  const posts = p.run(p.model.rebase(p.state.text, 2, p.scene));
  assert.equal(posts.length, 1);
  assert.equal(posts[0].base, 2);
  p.accept(posts[0]);
  assert.equal(p.state.text, file([touch(base("a"), { x: 10 }), touch(base("b"), { y: 5 })]));
  assert.ok(post.base === 1);
});

test("when both changed the same element the later one wins for that element only (S4)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const [a, b] = p.scene.elements;
  const [post] = p.act([touch(a, { x: 10 }), b]);
  const agent = file([touch(base("a"), { x: 99 }), touch(base("b"), { y: 5 })]);
  p.state.text = agent;
  p.state.version = 2;
  p.run(p.model.changed([{ range: [0, encode(text).length], text: agent }], 2, p.scene));
  const posts = p.run(p.model.rebase(agent, 2, p.scene));
  p.accept(posts[0]);
  const parsed = JSON.parse(p.state.text).elements;
  assert.equal(parsed[0].x, 10, "the person's version of a");
  assert.equal(parsed[1].y, 5, "the agent's b");
  assert.ok(post);
});

test("a replace that is refused over and over gives up and shows the text", () => {
  const text = file([base("a")]);
  const p = page(text);
  p.act([touch(p.scene.elements[0], { x: 10 })]);
  let last;
  for (let k = 0; k < 3; k++) p.run(p.model.rebase(text, 1, p.scene));
  last = p.model.rebase(text, 1, p.scene);
  p.run(last);
  assert.equal(p.scene.elements[0].x, 0);
  assert.deepEqual(
    last.map((e) => e.kind),
    ["log", "notice", "load"],
  );
  assert.match(last[1].message, /not applied because the file was changing/);
});

test("a syntax error is reported with line and column and sends nothing (S7)", () => {
  const text = '{\n  "type": "excalidraw",\n  "elements": [\n    {"id": "a",,}\n  ]\n}';
  const model = new Model();
  const [effect] = model.init(text, 1);
  assert.equal(effect.kind, "error");
  assert.equal(effect.error.line, 4);
  assert.equal(effect.error.column, 16);
  assert.match(effect.error.message, /property name/);
  assert.deepEqual(model.update({ elements: [], files: {} }, false), []);
});

test("JSON that is not a scene is an error (S7)", () => {
  for (const text of ["[1, 2]", '{"type": "mermaid"}', '{"type": "excalidraw"}', '{"type":"excalidraw","elements":[1]}', "nope"]) {
    const [effect] = new Model().init(text, 1);
    assert.equal(effect.kind, "error", text);
    assert.ok(effect.error.line >= 1 && effect.error.column >= 1);
  }
});

test("fixing the text brings the drawing back (S7)", () => {
  const p = page("{");
  assert.equal(p.effects[0].kind, "error");
  const good = file([base("a")]);
  p.other(0, 1, good);
  assert.deepEqual(
    p.scene.elements.map((e) => e.id),
    ["a"],
  );
});

test("an empty file opens empty and the first edit writes a whole file (S8)", () => {
  for (const text of ["", "  \n"]) {
    const p = page(text);
    assert.equal(p.effects[0].kind, "load");
    assert.deepEqual(p.act([]), []);
    const [post] = p.act([base("r")]);
    assert.deepEqual(post.range, [0, encode(text).length]);
    p.accept(post);
    const parsed = JSON.parse(p.state.text);
    assert.deepEqual(Object.keys(parsed), ["type", "version", "source", "elements", "appState", "files"]);
    assert.equal(parsed.type, "excalidraw");
    assert.equal(parsed.source, "margin");
    assert.equal(parsed.elements.length, 1);
    // The next edit is a small one.
    const [next] = p.act([touch(p.scene.elements[0], { x: 3 })]);
    assert.ok(next.range[1] - next.range[0] < post.text.length);
  }
});

test("the new file text is Excalidraw's layout", () => {
  const text = newFileText([base("a"), base("gone", { isDeleted: true })], {});
  assert.equal(JSON.parse(text).elements.length, 1);
  assert.ok(text.startsWith('{\n  "type": "excalidraw",\n  "version": 2,\n  "source": "margin"'));
});

test("a theme change sends no replace and changes no text (S9)", () => {
  const p = page(file([base("a")]));
  const effects = p.model.theme({ mode: "dark", vars: { "bg-editor": "#111" } });
  assert.deepEqual(effects, [{ kind: "theme", mode: "dark", vars: { "bg-editor": "#111" } }]);
  assert.equal(p.run(effects).length, 0);
  assert.equal(p.model.theme({ mode: "light" })[0].mode, "light");
});

test("parse records the byte range of every element", () => {
  const text = file([base("a", { text: "é" }), base("b")]);
  const p = parse(encode(text));
  assert.equal(p.kind, "ok");
  assert.equal(p.items.length, 2);
  for (const item of p.items) assert.equal(JSON.parse(decode(p.bytes.slice(item.start, item.end))).id, item.id);
  assert.equal(p.unit, "  ");
  assert.equal(p.elemIndent, "    ");
});

test("what Excalidraw repairs on load is not an edit (S5)", () => {
  const model = new Model();
  const text = file([base("a")]);
  const [load] = model.init(text, 1);
  // Excalidraw bumped the version while it set up the scene.
  const scene = { elements: [touch(load.elements[0], { index: "a0" })], files: {} };
  assert.deepEqual(model.update(scene, false), []);
  const [post] = model.update({ elements: [touch(scene.elements[0], { x: 5 })], files: {} }, false);
  assert.equal(post.message.t, "replace");
});

test("an agent edit that keeps the element's version still reaches the scene (S3)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  const edited = file([base("a"), base("b", { x: 300 })]);
  p.other(0, encode(text).length, edited);
  assert.equal(p.scene.elements[1].x, 300);
  assert.equal(p.scene.elements[0].x, 0);
  assert.notEqual(p.scene.elements[1].version, 1, "the scene sees a new version");
  // Nothing is sent back for it.
  assert.deepEqual(p.act(p.scene.elements), []);
});

test("an agent edit held during a gesture shows when it ends, with the version kept (S4)", () => {
  const text = file([base("a"), base("b")]);
  const p = page(text);
  p.act([touch(p.scene.elements[0], { x: 10 }), p.scene.elements[1]], true);
  p.other(0, encode(text).length, file([base("a"), base("b", { y: 66 })]));
  const posts = p.act(p.scene.elements, false);
  assert.equal(p.scene.elements[1].y, 66);
  p.accept(posts[0]);
  const parsed = JSON.parse(p.state.text).elements;
  assert.equal(parsed[0].x, 10);
  assert.equal(parsed[1].y, 66);
});

// The file the "+" menu creates (templates/drawing.excalidraw), as it is on disk.
const TEMPLATE = readFileSync(new URL("../templates/drawing.excalidraw", import.meta.url), "utf8");

test("the template is what a new file text is, so opening it is no edit (S4)", () => {
  assert.equal(TEMPLATE, newFileText([], {}));
  const p = page(TEMPLATE);
  assert.equal(p.effects.length, 1);
  assert.equal(p.effects[0].kind, "load");
  assert.deepEqual(p.effects[0].elements, []);
  assert.deepEqual(p.state.posts, []);
  assert.deepEqual(p.act([]), []);
  assert.deepEqual(p.state.posts, []);
});

test("the first element goes into the template's empty list as valid JSON in its style (S4)", () => {
  const p = page(TEMPLATE);
  const posts = p.act([base("r")]);
  assert.equal(posts.length, 1);
  p.accept(posts[0]);
  const parsed = JSON.parse(p.state.text);
  assert.equal(parsed.elements.length, 1);
  assert.equal(parsed.elements[0].id, "r");
  assert.deepEqual(parsed.appState, JSON.parse(TEMPLATE).appState);
  assert.deepEqual(parsed.files, {});
  assert.equal(parse(encode(p.state.text)).items.length, 1);
  // The element is indented like the file's own lines.
  assert.ok(p.state.text.includes('  "elements": [\n    {\n      "id": "r"'));
  // A second element and a move are small edits against the new text.
  const [more] = p.act([...p.scene.elements, base("s")]);
  p.accept(more);
  assert.equal(JSON.parse(p.state.text).elements.length, 2);
  assert.equal(parse(encode(p.state.text)).items.length, 2);
});

test("an agent edit on the untouched template reaches the scene (S5)", () => {
  const p = page(TEMPLATE);
  const at = byteIndex(TEMPLATE, "[]");
  const element = JSON.stringify(base("agent"));
  p.other(at, at + 2, "[" + element + "]");
  assert.deepEqual(p.state.posts, []);
  assert.deepEqual(p.scene.elements.map((e) => e.id), ["agent"]);
});
