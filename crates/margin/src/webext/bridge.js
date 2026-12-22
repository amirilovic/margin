// Margin's bridge, in the main frame of a web extension's page. The frames the page shows never
// get it. `__marginPost` is Margin's own way to post a message to it.
const queue = [];
const margin = {
  // Sends a message (an object) to Margin.
  post(message) {
    __marginPost(JSON.stringify(message));
  },
  // The page sets this to a function that takes one message from Margin.
  receive: null,
};
window.margin = margin;
// Margin calls this with each message. A message that arrives before the page sets `receive`
// waits for it.
window.__marginReceive = function (message) {
  if (margin.receive) {
    margin.receive(message);
  } else {
    queue.push(message);
  }
};
Object.defineProperty(margin, "flush", {
  value() {
    while (margin.receive && queue.length) margin.receive(queue.shift());
  },
});
