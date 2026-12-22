// Ports every test of crates/margin/src/editors/html/source.rs.
import test from "node:test";
import assert from "node:assert/strict";

import { parse, textEdit, gapEdit, deleteRange, applyEdit, decodeEntity } from "./source.js";

const enc = new TextEncoder();
const dec = new TextDecoder("utf-8", { ignoreBOM: true });
const slice = (text, [s, e]) => dec.decode(enc.encode(text).slice(s, e));

const PAGE =
  "﻿<!doctype html>\r\n<html lang=\"en\">\r\n<head><title>T</title></head>\r\n<body>\r\n  <!-- hero -->\r\n  <section class=\"pricing\">\r\n    <h2>Choose a plan</h2>\r\n    <p class=\"lede\">Every plan ships whole beans.\r\n      Pause or cancel &amp; more.</p>\r\n    <p>Second <b>bold</b></p>\r\n  </section>\r\n</body>\r\n</html>\r\n";

const SECTION = [["html", 1], ["body", 1], ["section", 1]];
const h2Path = [...SECTION, ["h2", 1]];
const p1Path = [...SECTION, ["p", 1]];

test("finds_elements_by_path", () => {
  const src = parse(PAGE);
  const h2 = src.find(h2Path);
  assert.equal(slice(PAGE, h2.range), "<h2>Choose a plan</h2>");
  assert.equal(slice(PAGE, h2.content), "Choose a plan");
  assert.ok(h2.textOnly);
  const p2 = src.find([...SECTION, ["p", 2]]);
  assert.ok(!p2.textOnly);
  assert.equal(src.find([["html", 1], ["body", 1], ["nav", 1]]), null);
});

test("text_after_a_line_break_is_its_parents_text", () => {
  const page =
    "<div><h4>Summary</h4><br>It was a call.<br><h4>Decisions</h4><br>None.<br></div>";
  const src = parse(page);
  const div = src.find([["html", 1], ["body", 1], ["div", 1]]);
  assert.equal(div.gaps.length, 7);
  let edit = gapEdit(page, div, 2, "It was a call.", "It was a short call.");
  assert.equal(
    applyEdit(page, edit),
    "<div><h4>Summary</h4><br>It was a short call.<br><h4>Decisions</h4><br>None.<br></div>",
  );
  edit = gapEdit(page, div, 5, "None.", "One.");
  assert.equal(
    applyEdit(page, edit),
    "<div><h4>Summary</h4><br>It was a call.<br><h4>Decisions</h4><br>One.<br></div>",
  );
});

test("text_beside_child_elements_is_edited_in_its_gap", () => {
  let page = '<p>Read the <a href="x.html">guide</a> first &amp; then ask.</p>';
  let src = parse(page);
  const p = src.find([["html", 1], ["body", 1], ["p", 1]]);
  assert.ok(!p.textOnly);
  assert.equal(p.gaps.length, 2);
  let edit = gapEdit(page, p, 1, " first & then ask.", " first & then reply.");
  assert.equal(
    applyEdit(page, edit),
    '<p>Read the <a href="x.html">guide</a> first &amp; then reply.</p>',
  );
  edit = gapEdit(page, p, 0, "Read the ", "See the ");
  assert.equal(
    applyEdit(page, edit),
    '<p>See the <a href="x.html">guide</a> first &amp; then ask.</p>',
  );

  page =
    "<div>\r\n  <h3>Summary</h3>\r\n  This was a call.\r\n  <h3>Decisions</h3>\r\n  None.\r\n</div>";
  src = parse(page);
  const div = src.find([["html", 1], ["body", 1], ["div", 1]]);
  assert.equal(div.gaps.length, 3);
  edit = gapEdit(page, div, 1, "\n  This was a call.\n  ", "This was a short call.");
  assert.equal(
    applyEdit(page, edit),
    "<div>\r\n  <h3>Summary</h3>\r\n  This was a short call.\r\n  <h3>Decisions</h3>\r\n  None.\r\n</div>",
  );
  assert.throws(() => gapEdit(page, div, 9, "x", "y"));
  assert.throws(() => gapEdit(page, div, 2, "Other.", "y"));
});

test("an_implied_last_step_is_not_its_parent", () => {
  const src = parse("<table><tr><td>Cell</td></tr></table>");
  assert.equal(src.find([["html", 1], ["body", 1], ["table", 1], ["tbody", 1]]), null);
});

test("signatures_and_paths_back_from_ranges", () => {
  let src = parse(PAGE);
  const p = src.find(p1Path);
  assert.equal(p.tag, "p");
  assert.deepEqual(p.classes, ["lede"]);
  const sig = (tag, id, cls) => ({ tag, id, class: cls });
  assert.ok(p.matches(sig("P", "", "lede")));
  assert.ok(p.matches(sig("p", "", "lede loaded")));
  assert.ok(!p.matches(sig("p", "", "")));
  assert.ok(!p.matches(sig("div", "", "lede")));
  assert.ok(!p.matches(sig("p", "x", "lede")));
  assert.deepEqual(src.pathOf(p.range), [
    ["html", 1], ["body", 1], ["section", 1], ["p", 1],
  ]);
  assert.equal(src.pathOf([p.range[0], p.range[1] - 1]), null);
  const implied = "<h1>A</h1><p>B</p><p>C</p>";
  src = parse(implied);
  const start = enc.encode(implied.slice(0, implied.indexOf("<p>C"))).length;
  assert.deepEqual(src.pathOf([start, enc.encode(implied).length]), [["p", 2]]);
});

test("skips_elements_the_parser_implies", () => {
  const page = "<title>T</title>\n<h1>Hi</h1>\n<table><tr><td>Cell</td></tr></table>\n";
  const src = parse(page);
  const h1 = src.find([["html", 1], ["body", 1], ["h1", 1]]);
  assert.equal(slice(page, h1.range), "<h1>Hi</h1>");
  const td = src.find([
    ["html", 1], ["body", 1], ["table", 1], ["tbody", 1], ["tr", 1], ["td", 1],
  ]);
  assert.equal(slice(page, td.content), "Cell");
  const title = src.find([["html", 1], ["head", 1], ["title", 1]]);
  assert.equal(slice(page, title.content), "T");
});

test("a_word_change_touches_only_that_word", () => {
  const src = parse(PAGE);
  const p = src.find(p1Path);
  const old = "Every plan ships whole beans. Pause or cancel & more.";
  const neu = "Every plan ships whole beans. Pause, skip or cancel & more.";
  const edit = textEdit(PAGE, p, old, neu);
  assert.equal(edit[2], ", skip");
  const edited = applyEdit(PAGE, edit);
  assert.equal(edited, PAGE.replace("Pause or cancel", "Pause, skip or cancel"));
  assert.ok(edited.startsWith("﻿"));
  assert.equal(edited.split("\r\n").length, PAGE.split("\r\n").length);
});

test("edits_keep_entities_and_escape_new_text", () => {
  const src = parse(PAGE);
  const p = src.find(p1Path);
  const old = "Every plan ships whole beans. Pause or cancel & more.";
  const neu = "Every plan ships whole beans. Pause or cancel & more <soon>.";
  const edited = applyEdit(PAGE, textEdit(PAGE, p, old, neu));
  assert.ok(edited.includes("cancel &amp; more &lt;soon&gt;.</p>"), edited);
});

test("unchanged_text_is_no_edit_and_script_text_is_refused", () => {
  const src = parse(PAGE);
  const h2 = src.find(h2Path);
  assert.equal(textEdit(PAGE, h2, "Choose a plan", "Choose a plan"), null);
  assert.throws(() => textEdit(PAGE, h2, "Made by a script", "x"));
  const p2 = src.find([...SECTION, ["p", 2]]);
  assert.throws(() => textEdit(PAGE, p2, "Second bold", "Second"));
});

test("replacing_all_text_and_appending", () => {
  const src = parse(PAGE);
  const h2 = src.find(h2Path);
  assert.ok(
    applyEdit(PAGE, textEdit(PAGE, h2, "Choose a plan", "Pick one")).includes("<h2>Pick one</h2>"),
  );
  assert.ok(
    applyEdit(PAGE, textEdit(PAGE, h2, "Choose a plan", "Choose a plan now")).includes(
      "<h2>Choose a plan now</h2>",
    ),
  );
  assert.ok(applyEdit(PAGE, textEdit(PAGE, h2, "Choose a plan", "")).includes("<h2></h2>"));
});

test("a_skeleton_has_no_body_content", () => {
  const has = (t) => parse(t).hasBodyContent();
  assert.ok(
    !has(
      '<!doctype html>\n<html lang="en">\n<head>\n  <meta charset="utf-8">\n  <title>Untitled</title>\n</head>\n<body>\n\n</body>\n</html>\n',
    ),
  );
  assert.ok(!has(""));
  assert.ok(has(PAGE));
  assert.ok(has("<h1>Hi</h1>"));
  assert.ok(has("Just text"));
  assert.ok(has("<html><body><p>x</p></body></html>"));
});

test("entities_next_to_multibyte_text_decode_without_panicking", () => {
  const page = "<p>Tom &amp;éèàü &eacute; &times; &rarr; 日本語</p>";
  const src = parse(page);
  const p = src.find([["html", 1], ["body", 1], ["p", 1]]);
  const edit = textEdit(page, p, "Tom &éèàü é × → 日本語", "Tom &éèàü é × → 日本語!");
  assert.equal(applyEdit(page, edit), "<p>Tom &amp;éèàü &eacute; &times; &rarr; 日本語!</p>");
  assert.deepEqual(decodeEntity("&amp;日本語"), ["&", 5]);
  assert.equal(decodeEntity("&日本語;"), null);
  assert.equal(decodeEntity("&unknown;"), null);
});

test("deleting_a_lone_element_takes_its_line", () => {
  let src = parse(PAGE);
  const h2 = src.find(h2Path);
  const edited = applyEdit(PAGE, [...deleteRange(PAGE, h2), ""]);
  assert.ok(edited.includes('<section class="pricing">\r\n    <p class="lede">'));
  const page = "<p>One <b>two</b> three</p>";
  src = parse(page);
  const b = src.find([["html", 1], ["body", 1], ["p", 1], ["b", 1]]);
  assert.equal(applyEdit(page, [...deleteRange(page, b), ""]), "<p>One  three</p>");
});
