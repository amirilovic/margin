"use strict";
/* The viewer of DeckCraft's web page export. It is one inline script: Margin's CSP lets it run by */
/* its hash, so it has no eval, no handler attributes and no network use. */
const SWIPE = 40;
const IDLE_MS = 2500;

/* The slide index after a step, kept inside 0..count-1. */
function clampIndex(index, count) {
  return Math.min(Math.max(index, 0), Math.max(count - 1, 0));
}

/* -1 for a swipe right (back), 1 for a swipe left (forward), 0 for a move that is too short or */
/* mostly vertical. */
function swipeStep(dx, dy) {
  if (Math.abs(dx) < SWIPE || Math.abs(dx) < Math.abs(dy)) return 0;
  return dx < 0 ? 1 : -1;
}

function start() {
  const stage = document.getElementById("stage");
  const bar = document.getElementById("bar");
  const count = document.getElementById("count");
  const full = document.getElementById("full");
  const slides = Array.prototype.slice.call(stage.querySelectorAll("img"));
  let current = 0;
  let idle = 0;

  function show(index) {
    current = clampIndex(index, slides.length);
    for (let i = 0; i < slides.length; i++) {
      slides[i].className = i === current ? "on" : "";
    }
    count.textContent = current + 1 + " / " + slides.length;
  }

  function fullscreenElement() {
    return document.fullscreenElement || document.webkitFullscreenElement || null;
  }
  function toggleFullscreen() {
    const root = document.documentElement;
    if (fullscreenElement()) {
      const exit = document.exitFullscreen || document.webkitExitFullscreen;
      if (exit) exit.call(document);
    } else {
      const enter = root.requestFullscreen || root.webkitRequestFullscreen;
      if (enter) enter.call(root);
    }
  }

  function wake() {
    bar.classList.remove("idle");
    document.body.classList.remove("idle");
    clearTimeout(idle);
    idle = setTimeout(function () {
      bar.classList.add("idle");
      document.body.classList.add("idle");
    }, IDLE_MS);
  }

  document.addEventListener("keydown", function (event) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    wake();
    const key = event.key;
    if (key === "ArrowRight" || key === " " || key === "ArrowDown" || key === "PageDown") {
      show(current + 1);
    } else if (key === "ArrowLeft" || key === "ArrowUp" || key === "PageUp") {
      show(current - 1);
    } else if (key === "Home") {
      show(0);
    } else if (key === "End") {
      show(slides.length - 1);
    } else if (key === "f" || key === "F") {
      toggleFullscreen();
    } else {
      return;
    }
    event.preventDefault();
  });

  stage.addEventListener("click", function () {
    wake();
    show(current + 1);
  });

  let touch = null;
  stage.addEventListener(
    "touchstart",
    function (event) {
      const t = event.changedTouches[0];
      touch = { x: t.clientX, y: t.clientY };
    },
    { passive: true }
  );
  stage.addEventListener("touchend", function (event) {
    if (!touch) return;
    const t = event.changedTouches[0];
    const step = swipeStep(t.clientX - touch.x, t.clientY - touch.y);
    touch = null;
    wake();
    if (step !== 0) {
      /* A swipe is not a click. */
      event.preventDefault();
      show(current + step);
    }
  });

  document.getElementById("prev").addEventListener("click", function (event) {
    event.stopPropagation();
    show(current - 1);
  });
  document.getElementById("next").addEventListener("click", function (event) {
    event.stopPropagation();
    show(current + 1);
  });
  full.addEventListener("click", function (event) {
    event.stopPropagation();
    toggleFullscreen();
  });
  document.addEventListener("mousemove", wake);
  document.addEventListener("touchstart", wake, { passive: true });

  show(0);
  wake();
}

start();
