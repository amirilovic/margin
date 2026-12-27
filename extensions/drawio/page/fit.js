// When a diagram page fits its first view. The file has no view of its own (zoom and scroll are
// not in it), so the page fits the diagram to the window. A tab opened in the background has no
// real size until it is shown, and then gets the window's size in one or more steps. So a fit
// waits until a size has held for `settle` ms, fits to that size, and fits again when the size
// changes later, until the person touches the view. After a touch it never fits again.
//
// No DOM and no timers here: the page passes the clock in, so node can test the rule. This file
// is the same in the Excalidraw and draw.io extensions.

export class FirstView {
  constructor({ minWidth = 200, minHeight = 120, settle = 150 } = {}) {
    this.minWidth = minWidth;
    this.minHeight = minHeight;
    this.settle = settle;
    this.touched = false;
    // The last size that counted, and when it first showed.
    this.seen = null;
    this.changedAt = 0;
    // The size the last fit was made for.
    this.fitted = null;
  }

  // The page's size now, in CSS px. Sizes below the minimum are not a size a person can see.
  size(width, height, now) {
    if (width < this.minWidth || height < this.minHeight) return;
    if (this.seen && this.seen.width === width && this.seen.height === height) return;
    this.seen = { width, height };
    this.changedAt = now;
  }

  // The person acted on the view: they zoomed, scrolled or pressed a key. The page's own
  // changes (the agent's edits, a theme) are not touches.
  touch() {
    this.touched = true;
  }

  // The size to fit to if a fit is due at `now`, else null. A fit that is returned is counted as
  // made.
  due(now) {
    if (this.touched || !this.seen) return null;
    if (this.fitted && this.fitted.width === this.seen.width && this.fitted.height === this.seen.height) return null;
    if (now - this.changedAt < this.settle) return null;
    this.fitted = this.seen;
    return this.seen;
  }
}
