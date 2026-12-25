// The HTML extension's page. It shows the user's document in a sandboxed frame, follows the
// text Margin holds, and turns what the inspector reports in that frame into `replace` messages.
// Margin sends the text and every change to it. Nothing here keeps the document across a
// restart: the text lives in Margin.
import { Model } from "./model.js";

const RELOAD_MS = 120;
const frame = document.getElementById("user");
const notice = document.getElementById("notice");
const model = new Model();
let frameUrl = "";
let accent = "#007aff";
let reloadTimer = 0;
let noticeTimer = 0;

function post(message) {
  window.margin.post(message);
}

function applyTheme(theme) {
  const root = document.documentElement;
  for (const [name, value] of Object.entries(theme.vars || {})) {
    root.style.setProperty("--margin-" + name, value);
  }
  root.style.colorScheme = theme.mode === "dark" ? "dark" : "light";
  if (theme.vars && theme.vars.accent) accent = theme.vars.accent;
}

function say(text) {
  clearTimeout(noticeTimer);
  notice.textContent = text;
  notice.hidden = false;
  noticeTimer = setTimeout(() => (notice.hidden = true), 4000);
}

function schedule(now) {
  if (model.reloadPending && !now) return;
  model.reloadPending = true;
  clearTimeout(reloadTimer);
  reloadTimer = setTimeout(runReload, now ? 0 : RELOAD_MS);
}

function runReload() {
  const effects = model.reload();
  for (const effect of effects) {
    if (effect.kind === "load") {
      const url = new URL(frameUrl);
      url.searchParams.set("load", String(effect.generation));
      frame.src = url.href;
    }
  }
  // Waiting on typing in the page: the pending reload runs when it ends.
  model.reloadPending = false;
}

function run(effects) {
  for (const effect of effects) {
    switch (effect.kind) {
      case "post":
        post(effect.message);
        break;
      case "fail":
        say(effect.reason);
        // The page shows what the source refused; load the text again.
        model.loaded = null;
        schedule(true);
        break;
      case "scheduleReload":
        schedule(effect.now);
        break;
    }
  }
}

// What Margin sends.
function receive(message) {
  switch (message.t) {
    case "init": {
      frameUrl = message.frameUrl;
      applyTheme(message.theme);
      model.loaded = null;
      model.selection = null;
      run(model.setText(message.text, message.version));
      schedule(true);
      break;
    }
    case "changed":
      run(model.applyChanges(message.changes, message.version));
      break;
    case "rebase":
      model.loaded = null;
      run(model.setText(message.text, message.version));
      break;
    case "view":
      run(model.setView(message.mode));
      break;
    case "theme":
      applyTheme(message.theme);
      post({ t: "configure", command: { accent } });
      break;
    case "inspect": {
      let inner;
      try {
        inner = JSON.parse(message.message);
      } catch (error) {
        return;
      }
      if (inner.t === "hello") {
        post({ t: "configure", command: model.configureCommand(accent) });
        return;
      }
      run(model.inspect(inner));
      break;
    }
  }
}

window.margin.receive = receive;
window.margin.flush();
post({ t: "ready" });
