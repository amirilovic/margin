"use strict";
// The viewer of FigCraft's HTML export. It is one inline script: Margin's CSP lets it run by its
// hash, so it has no eval, no handler attributes and no network use.
const MIN_SCALE = 0.02;
const MAX_SCALE = 64;
const FIT_MARGIN = 48;
const WHEEL_ZOOM = 0.01;
const STEP = 1.25;

function clampScale(s) {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, s));
}

// The view after scaling by `factor` with the point (px, py) of the window staying where it is.
function zoomAt(view, factor, px, py) {
  const s = clampScale(view.s * factor);
  const k = s / view.s;
  return { s: s, x: px - (px - view.x) * k, y: py - (py - view.y) * k };
}

// The view that shows a w by h picture whole, centred, in a window of vw by vh.
function fitView(w, h, vw, vh) {
  const room = Math.max(1, Math.min(vw, vh) / 2);
  const margin = Math.min(FIT_MARGIN, room / 2);
  const s = clampScale(Math.min((vw - 2 * margin) / w, (vh - 2 * margin) / h));
  return { s: s, x: (vw - w * s) / 2, y: (vh - h * s) / 2 };
}

// The view after the window changes from (ow, oh) to (nw, nh), keeping the centre.
function resizeView(view, ow, oh, nw, nh) {
  return { s: view.s, x: view.x + (nw - ow) / 2, y: view.y + (nh - oh) / 2 };
}

function start() {
  const stage = document.getElementById("stage");
  const wrap = document.getElementById("wrap");
  const empty = document.getElementById("empty");
  const pct = document.getElementById("pct");
  const list = document.getElementById("pages");
  const templates = Array.prototype.slice.call(document.querySelectorAll("template[data-page]"));
  let view = { s: 1, x: 0, y: 0 };
  let size = { w: 1, h: 1 };
  let win = { w: stage.clientWidth, h: stage.clientHeight };
  let idle = 0;
  let current = -1;

  function paint() {
    wrap.style.transform = "translate(" + view.x + "px," + view.y + "px) scale(" + view.s + ")";
    pct.textContent = Math.round(view.s * 100) + "%";
  }

  // `will-change` keeps the picture as one raster layer while it moves and is dropped soon after,
  // so a still picture is drawn sharp at its scale.
  function moving() {
    wrap.style.willChange = "transform";
    clearTimeout(idle);
    idle = setTimeout(function () {
      wrap.style.willChange = "auto";
    }, 200);
  }

  function set(next) {
    view = next;
    moving();
    paint();
  }

  function fit() {
    set(fitView(size.w, size.h, win.w, win.h));
  }

  function zoom(factor, px, py) {
    set(zoomAt(view, factor, px, py));
  }

  function show(index) {
    const template = templates[index];
    if (!template) return;
    current = index;
    wrap.textContent = "";
    wrap.appendChild(template.content.cloneNode(true));
    stage.style.background = template.getAttribute("data-bg") || "#f5f5f5";
    const svg = wrap.querySelector("svg");
    empty.hidden = !!svg;
    if (svg) {
      const box = svg.viewBox && svg.viewBox.baseVal;
      size = {
        w: parseFloat(svg.getAttribute("width")) || (box && box.width) || 1,
        h: parseFloat(svg.getAttribute("height")) || (box && box.height) || 1,
      };
      wrap.style.width = size.w + "px";
      wrap.style.height = size.h + "px";
      wrap.hidden = false;
      fit();
    } else {
      wrap.hidden = true;
      view = { s: 1, x: 0, y: 0 };
      pct.textContent = "";
    }
    const buttons = list.querySelectorAll("button");
    for (let i = 0; i < buttons.length; i++) {
      if (i === index) buttons[i].setAttribute("aria-current", "page");
      else buttons[i].removeAttribute("aria-current");
    }
  }

  const centre = function () {
    return { x: win.w / 2, y: win.h / 2 };
  };
  function stepBy(factor) {
    const c = centre();
    zoom(factor, c.x, c.y);
  }
  function local(event) {
    const r = stage.getBoundingClientRect();
    return { x: event.clientX - r.left, y: event.clientY - r.top };
  }

  let drag = null;
  stage.addEventListener("pointerdown", function (event) {
    if (event.button !== 0) return;
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY };
    stage.setPointerCapture(event.pointerId);
    stage.classList.add("dragging");
    moving();
  });
  stage.addEventListener("pointermove", function (event) {
    if (!drag || drag.id !== event.pointerId) return;
    set({ s: view.s, x: view.x + event.clientX - drag.x, y: view.y + event.clientY - drag.y });
    drag.x = event.clientX;
    drag.y = event.clientY;
  });
  function release(event) {
    if (!drag || drag.id !== event.pointerId) return;
    drag = null;
    stage.classList.remove("dragging");
  }
  stage.addEventListener("pointerup", release);
  stage.addEventListener("pointercancel", release);

  stage.addEventListener(
    "wheel",
    function (event) {
      event.preventDefault();
      const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? win.h : 1;
      const dx = event.deltaX * unit;
      const dy = event.deltaY * unit;
      if (event.ctrlKey || event.metaKey) {
        const p = local(event);
        zoom(Math.exp(-dy * WHEEL_ZOOM), p.x, p.y);
      } else {
        set({ s: view.s, x: view.x - dx, y: view.y - dy });
      }
    },
    { passive: false }
  );

  // Safari sends gestures for a trackpad pinch, not Ctrl+wheel.
  let base = 1;
  stage.addEventListener("gesturestart", function (event) {
    event.preventDefault();
    base = view.s;
  });
  stage.addEventListener("gesturechange", function (event) {
    event.preventDefault();
    const p = local(event);
    zoom((base * event.scale) / view.s, p.x, p.y);
  });
  stage.addEventListener("gestureend", function (event) {
    event.preventDefault();
  });

  document.addEventListener("keydown", function (event) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "+" || event.key === "=") stepBy(STEP);
    else if (event.key === "-" || event.key === "_") stepBy(1 / STEP);
    else if (event.key === "0") fit();
    else return;
    event.preventDefault();
  });
  document.getElementById("zoom-in").addEventListener("click", function () {
    stepBy(STEP);
  });
  document.getElementById("zoom-out").addEventListener("click", function () {
    stepBy(1 / STEP);
  });
  document.getElementById("zoom-fit").addEventListener("click", fit);

  window.addEventListener("resize", function () {
    const next = { w: stage.clientWidth, h: stage.clientHeight };
    set(resizeView(view, win.w, win.h, next.w, next.h));
    win = next;
  });

  if (templates.length > 1) {
    templates.forEach(function (template, index) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = template.getAttribute("data-name");
      button.addEventListener("click", function () {
        show(index);
      });
      list.appendChild(button);
    });
  } else {
    list.hidden = true;
  }
  let first = 0;
  templates.forEach(function (template, index) {
    if (template.hasAttribute("data-start")) first = index;
  });
  show(first);
}

if (typeof document === "undefined") {
  module.exports = { zoomAt, fitView, resizeView, clampScale, MIN_SCALE, MAX_SCALE };
} else {
  start();
}
