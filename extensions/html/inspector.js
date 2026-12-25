// Margin's inspector for the HTML editor's rendered mode. It outlines the element under the
// pointer, selects an element on click, edits an element's text in place on double-click and
// deletes the selected element with Delete. It never changes the page's source: it reports each
// change to Margin, which edits the source bytes and reloads the page.
//
// It runs in the frame that shows the user's page, in a content world the page's own scripts
// cannot see. The extension's page configures it through `__marginConfigure(command)` (relayed
// by Margin), and it talks back only through the web view's message handler for that world.
// Margin hands what it says to the extension's page, which makes the source edits.
(function () {
  "use strict";
  // Only in the sandboxed frame that holds the user's document, never in the extension's page.
  if (window.top === window || location.protocol !== "margin-user:") return;

  var accent = "#007aff";
  var host = null, root = null, hoverBox = null, hoverTag = null, selBox = null, selTag = null;
  var hovered = null, selected = null, editing = null, editingOld = "";
  // While a run of text inside mixed content is edited: its element and which gap between the
  // element's child elements and comments it is (0 is before the first).
  var editingGap = null;
  var scrollTimer = 0, pendingSelect = null, pendingPath = null;
  // The load Margin gave this page. Messages carry it, so Margin ignores those about a page it
  // has since replaced.
  var gen = 0;
  // Only real input counts: events a page script dispatches cross into this world too, and
  // must not select, edit, delete or open anything.
  var trustedOnly = true;
  // Off in the editor's Preview: the page behaves as in a browser and nothing is drawn on it.
  // On by default, so a core that never sends `inspect` behaves as before.
  var inspecting = true;
  // @capture-begin
  // Evidence runs drive the page with synthetic events.
  trustedOnly = false;
  // @capture-end
  function real(e) { return e.isTrusted || !trustedOnly; }

  // `__marginPost` comes from Margin's web view, which wraps this script. It is the first thing
  // a load of the frame says, so the page can configure the inspector for that load.
  function hello() {
    try { __marginPost(JSON.stringify({ t: "hello" })); } catch (e) { /* the page went away */ }
  }
  hello();

  function post(message) {
    message.gen = gen;
    try { __marginPost(JSON.stringify(message)); } catch (e) { /* the page went away */ }
  }

  // What Margin checks the source element against: positions shift when scripts add elements,
  // tags, ids and classes do not.
  function sigOf(el) {
    return { tag: el.tagName.toLowerCase(), id: el.getAttribute("id") || "", class: el.getAttribute("class") || "" };
  }

  function isOurs(node) { return node === host || (host && host.contains(node)); }

  function ensureOverlay() {
    if (host && host.isConnected) return;
    host = document.createElement("margin-inspector");
    host.setAttribute("aria-hidden", "true");
    host.style.cssText = "all:initial;position:fixed;inset:0;pointer-events:none;z-index:2147483647;";
    root = host.attachShadow({ mode: "closed" });
    root.innerHTML =
      "<style>" +
      ".box{position:fixed;display:none;pointer-events:none;box-sizing:border-box;border-radius:2px}" +
      ".hover{outline:1px solid var(--a);background:color-mix(in srgb,var(--a) 8%,transparent)}" +
      ".sel{outline:2px solid var(--a);outline-offset:3px}" +
      ".tag{position:fixed;display:none;pointer-events:none;height:18px;padding:0 6px;border-radius:4px;" +
      "font:500 11px/18px -apple-system,BlinkMacSystemFont,sans-serif;white-space:nowrap;background:var(--a);color:#fff}" +
      ".tag.quiet{background:#fbfbfb;color:rgba(0,0,0,.85);border:1px solid rgba(0,0,0,.16);line-height:16px}" +
      ".tag i{font-style:normal;opacity:.75;margin-left:6px}" +
      "</style>" +
      "<div class='box hover'></div><div class='tag quiet'></div><div class='box sel'></div><div class='tag'></div>";
    hoverBox = root.children[1]; hoverTag = root.children[2];
    selBox = root.children[3]; selTag = root.children[4];
    host.style.setProperty("--a", accent);
    document.documentElement.appendChild(host);
  }

  function cssStep(el, short) {
    var tag = el.tagName.toLowerCase();
    if (el.id && document.querySelectorAll("#" + CSS.escape(el.id)).length === 1) return "#" + CSS.escape(el.id);
    var classes = Array.prototype.slice.call(el.classList, 0, short ? 2 : 8);
    var step = tag + classes.map(function (c) { return "." + CSS.escape(c); }).join("");
    if (short) return step;
    var parent = el.parentElement;
    if (parent) {
      var same = Array.prototype.filter.call(parent.children, function (s) {
        return s.matches(step);
      });
      if (same.length > 1) {
        var n = 1;
        for (var s = el.previousElementSibling; s; s = s.previousElementSibling) {
          if (s.tagName === el.tagName) n++;
        }
        step += ":nth-of-type(" + n + ")";
      }
    }
    return step;
  }

  // A CSS selector that matches only `el`: the shortest chain of steps up from it that is unique.
  function selectorOf(el) {
    var steps = [];
    for (var node = el; node && node.nodeType === 1; node = node.parentElement) {
      var step = cssStep(node, false);
      steps.unshift(step);
      if (step.charAt(0) === "#" || node === document.documentElement) break;
      var unique = false;
      try { unique = document.querySelectorAll(steps.join(" > ")).length === 1; } catch (e) { unique = false; }
      if (unique) break;
    }
    return steps.join(" > ");
  }

  function labelOf(el) {
    var me = cssStep(el, true);
    var parent = el.parentElement;
    if (!parent || parent === document.body || parent === document.documentElement || me.charAt(0) === "#") return me;
    return cssStep(parent, true) + " > " + me;
  }

  // The element's path from <html>: tag and position among siblings with that tag.
  function pathOf(el) {
    var path = [];
    for (var node = el; node && node.nodeType === 1; node = node.parentElement) {
      var n = 1;
      for (var s = node.previousElementSibling; s; s = s.previousElementSibling) {
        if (s.tagName === node.tagName) n++;
      }
      path.unshift([node.tagName.toLowerCase(), n]);
    }
    return path;
  }

  function place(box, tag, el, text, below) {
    if (!el || !el.isConnected) { box.style.display = "none"; tag.style.display = "none"; return; }
    var r = el.getBoundingClientRect();
    box.style.display = "block";
    box.style.left = r.left + "px"; box.style.top = r.top + "px";
    box.style.width = r.width + "px"; box.style.height = r.height + "px";
    if (text === null) { tag.style.display = "none"; return; }
    tag.innerHTML = text;
    tag.style.display = "block";
    tag.style.left = Math.max(0, r.left - 5) + "px";
    var top = below ? r.bottom + 9 : r.top - 27;
    if (top < 2) top = r.bottom + 9;
    tag.style.top = top + "px";
  }

  function esc(s) { return s.replace(/[&<>]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c]; }); }

  function redraw() {
    if (!host) return;
    place(hoverBox, hoverTag, hovered && hovered !== selected ? hovered : null,
      hovered ? esc(labelOf(hovered)) : null, false);
    if (editing) {
      place(selBox, selTag, editing, "Editing " + esc(cssStep(editingGap ? editingGap.parent : editing, true)) + "<i>Return to save · Esc to cancel</i>", true);
    } else if (selected) {
      var r = selected.getBoundingClientRect();
      place(selBox, selTag, selected, esc(labelOf(selected)) + "<i>" + Math.round(r.width) + " × " + Math.round(r.height) + "</i>", false);
    } else {
      place(selBox, selTag, null, null, false);
    }
  }

  function select(el, report) {
    selected = el;
    ensureOverlay();
    redraw();
    if (report) {
      post(el ? { t: "select", path: pathOf(el), sig: sigOf(el), label: labelOf(el), selector: selectorOf(el) } : { t: "select", path: null });
    }
  }

  function editable(el) {
    if (!el || el === document.body || el === document.documentElement) return false;
    if (el.children.length !== 0) return false;
    var tag = el.tagName.toLowerCase();
    return ["script", "style", "img", "input", "textarea", "select", "video", "audio", "canvas", "svg", "iframe"].indexOf(tag) < 0;
  }

  function startEdit(el) {
    editing = el;
    editingOld = el.textContent;
    el.setAttribute("contenteditable", "plaintext-only");
    el.focus();
    select(el, true);
    post({ t: "editing", on: true });
  }

  // The gap a direct text child sits in: how many element and comment siblings come before it.
  function gapOf(node) {
    var k = 0;
    for (var s = node.previousSibling; s; s = s.previousSibling) {
      if (s.nodeType === 1 || s.nodeType === 8) k++;
    }
    return k;
  }

  // A run of text in an element that also holds elements, such as a paragraph with a link or
  // text after a heading: the run is wrapped in an editable span of ours for the edit, so the
  // element's other children stay as they are.
  function startGapEdit(parent, node) {
    var gap = gapOf(node);
    var span = document.createElement("span");
    span.setAttribute("data-margin-edit", "");
    parent.insertBefore(span, node);
    span.appendChild(node);
    editingGap = { parent: parent, gap: gap };
    editing = span;
    editingOld = node.data;
    span.setAttribute("contenteditable", "plaintext-only");
    span.focus();
    select(parent, true);
    post({ t: "editing", on: true });
  }

  function finishEdit(commit) {
    var el = editing;
    if (!el) return;
    editing = null;
    el.removeAttribute("contenteditable");
    var text = el.textContent;
    var gap = editingGap;
    editingGap = null;
    if (gap) {
      // Put the run back as one text node, typed or not.
      el.replaceWith(document.createTextNode(commit ? text : editingOld));
      redraw();
      if (commit && text !== editingOld) {
        post({ t: "editgap", path: pathOf(gap.parent), sig: sigOf(gap.parent), gap: gap.gap, old: editingOld, new: text });
      }
      post({ t: "editing", on: false });
      return;
    }
    if (!commit) el.textContent = editingOld;
    redraw();
    if (commit && text !== editingOld) {
      post({ t: "edit", path: pathOf(el), sig: sigOf(el), old: editingOld, new: text });
    }
    post({ t: "editing", on: false });
  }

  function linkOf(node) {
    for (; node && node.nodeType === 1; node = node.parentElement) {
      if (node.tagName === "A" && node.hasAttribute("href")) return node;
    }
    return null;
  }

  document.addEventListener("mousemove", function (e) {
    if (!inspecting || !real(e)) return;
    var el = e.target;
    if (el.nodeType !== 1 || isOurs(el) || el === document.documentElement) el = null;
    if (el !== hovered) { hovered = el; ensureOverlay(); redraw(); }
  }, { capture: true, passive: true });

  document.addEventListener("mouseleave", function () {
    if (!inspecting) return;
    hovered = null; redraw();
  }, true);

  document.addEventListener("click", function (e) {
    if (!real(e)) return;
    var el = e.target;
    if (el.nodeType !== 1 || isOurs(el)) return;
    if (inspecting && editing) {
      if (editing.contains(el)) return;
      finishEdit(true);
    }
    // A link opens through Margin: a local file in a tab, a web address in the browser. The
    // view itself never follows it; only a fragment of this page scrolls here.
    var link = linkOf(el);
    if (link) {
      var href = link.href;
      var here = location.href.split("#")[0];
      if (href.split("#")[0] === here && href.indexOf("#") >= 0) return;
      e.preventDefault();
      post({ t: "link", href: href });
      return;
    }
    if (!inspecting) return;
    if (el === document.documentElement || el === document.body) { select(null, true); return; }
    select(el, true);
  }, true);

  document.addEventListener("dblclick", function (e) {
    if (!inspecting || !real(e)) return;
    var el = e.target;
    if (el.nodeType !== 1 || isOurs(el) || editing) return;
    if (editable(el)) { startEdit(el); return; }
    // Text beside child elements: edit the run of text under the pointer.
    var at = document.caretRangeFromPoint ? document.caretRangeFromPoint(e.clientX, e.clientY) : null;
    var node = at && at.startContainer;
    if (node && node.nodeType === 3 && node.parentElement === el && node.data.trim() !== "" && editable(el.cloneNode(false))) {
      e.preventDefault();
      startGapEdit(el, node);
    }
  }, true);

  document.addEventListener("keydown", function (e) {
    if (!inspecting || !real(e)) return;
    if (editing) {
      if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); e.stopPropagation(); finishEdit(true); }
      else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); finishEdit(false); }
      return;
    }
    if (!selected) return;
    var active = document.activeElement;
    var typing = active && (active.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(active.tagName));
    if (typing) return;
    if (e.key === "Escape") { e.preventDefault(); select(null, true); }
    else if ((e.key === "Backspace" || e.key === "Delete") && !e.metaKey && !e.ctrlKey) {
      e.preventDefault(); e.stopPropagation();
      // One element per press: a held key repeats, and the page shows the old DOM until the
      // reload, so a second press must not reach its next sibling.
      if (e.repeat) return;
      var el = selected;
      select(null, false);
      post({ t: "delete", path: pathOf(el), sig: sigOf(el) });
    }
  }, true);

  document.addEventListener("focusout", function (e) {
    if (editing && e.target === editing) finishEdit(true);
  }, true);

  window.addEventListener("scroll", function () {
    redraw();
    clearTimeout(scrollTimer);
    scrollTimer = setTimeout(function () { post({ t: "scroll", x: window.scrollX, y: window.scrollY }); }, 150);
  }, { capture: true, passive: true });

  window.addEventListener("resize", redraw, { passive: true });

  // The element at a path in the source's terms, which leaves out elements the parser adds
  // (html, head, body, tbody): those are looked through.
  function elementAtPath(path) {
    var node = document;
    for (var i = 0; i < path.length; i++) {
      var next = throughImplied(node, path[i][0].toUpperCase(), path[i][1], 3);
      if (!next) return null;
      node = next;
    }
    return node === document ? null : node;
  }

  // The child, or the child of an element the parser added (html > body, table > tbody),
  // looked through up to `depth` levels.
  function throughImplied(parent, tag, nth, depth) {
    var found = nthChild(parent, tag, nth);
    if (found || depth === 0) return found;
    var kids = parent.children || [];
    for (var k = 0; k < kids.length; k++) {
      if (/^(HTML|HEAD|BODY|TBODY)$/.test(kids[k].tagName.toUpperCase())) {
        found = throughImplied(kids[k], tag, nth, depth - 1);
        if (found) return found;
      }
    }
    return null;
  }

  function nthChild(parent, tag, nth) {
    var seen = 0, kids = parent.children || [];
    for (var i = 0; i < kids.length; i++) {
      if (kids[i].tagName.toUpperCase() === tag && ++seen === nth) return kids[i];
    }
    return null;
  }

  // Preview: commit an edit in progress, then drop the hover and the selection and hide the overlay.
  // Nothing is reported to Margin, which clears its own selection when the view changes.
  function setInspecting(on) {
    if (on === inspecting) return;
    inspecting = on;
    if (on) return;
    finishEdit(true);
    hovered = null; selected = null;
    pendingSelect = null; pendingPath = null;
    redraw();
  }

  // After a load: the element Margin found in the source by its bytes, or else by selector.
  function applySelect() {
    if (!inspecting) { pendingSelect = null; pendingPath = null; return; }
    if (pendingSelect === null && pendingPath === null) return;
    var target = pendingPath ? elementAtPath(pendingPath) : null;
    if (!target && pendingSelect) {
      try { target = document.querySelector(pendingSelect); } catch (e) { target = null; }
    }
    pendingSelect = null; pendingPath = null;
    select(target, true);
  }

  document.addEventListener("DOMContentLoaded", function () { if (inspecting) ensureOverlay(); applySelect(); });

  Object.defineProperty(window, "__marginConfigure", {
    value: function (command) {
      if (command.inspect !== undefined) setInspecting(!!command.inspect);
      if (command.gen !== undefined) gen = command.gen;
      if (command.path !== undefined) pendingPath = command.path;
      if (command.accent) { accent = command.accent; if (host) host.style.setProperty("--a", accent); }
      if (command.scroll) window.scrollTo(command.scroll[0], command.scroll[1]);
      if (command.select !== undefined || command.path !== undefined) {
        pendingSelect = command.select || "";
        if (document.readyState !== "loading") applySelect();
      }
      // @capture-begin
      if (command.click) {
        // Evidence runs: a click or double-click on the element `command.click` selects.
        var el = document.querySelector(command.click);
        if (el) el.dispatchEvent(new MouseEvent(command.double ? "dblclick" : "click", { bubbles: true, cancelable: true, view: window }));
      }
      if (command.dbltext) {
        // A double-click on the first run of text directly in `command.dbltext`, at its position.
        var box = document.querySelector(command.dbltext), run = null;
        for (var c = box && box.firstChild; c; c = c.nextSibling) {
          if (c.nodeType === 3 && c.data.trim() !== "") { run = c; break; }
        }
        if (run) {
          var range = document.createRange();
          range.selectNodeContents(run);
          var b = range.getClientRects()[0];
          box.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, view: window, clientX: b.left + 4, clientY: b.top + b.height / 2 }));
        }
      }
      if (command.type !== undefined && editing) {
        editing.textContent = command.type;
        finishEdit(true);
      }
      if (command.key && selected && !editing) {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: command.key, bubbles: true, cancelable: true }));
      }
      // @capture-end
    },
  });
})();
