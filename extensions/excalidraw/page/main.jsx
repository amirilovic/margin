// The Excalidraw extension's page. Excalidraw draws the file and takes the person's hand edits.
// Margin holds the text. The model (model.js) turns each finished edit into one `replace`, and
// follows every change Margin reports (the agent, undo, another program).
import React, { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { CaptureUpdateAction, Excalidraw, MainMenu, restoreElements, serializeAsJSON } from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";
import "./page.css";
import { Model } from "./model.js";

let api = null;
let ui = { error: null, notice: null, theme: "light", initial: null };
let listener = null;
let noticeTimer = 0;

const model = new Model({
  restore: (elements) => restoreElements(elements, null, { repairBindings: true }),
  appState: () => JSON.parse(serializeAsJSON(api.getSceneElements(), api.getAppState(), {}, "local")).appState,
});

function post(message) {
  window.margin.post(message);
}

function log(message) {
  post({ t: "log", message: "excalidraw: " + message });
}

window.addEventListener("error", (e) => log("error: " + e.message + " " + (e.error && e.error.stack ? e.error.stack.slice(0, 400) : "")));
window.addEventListener("unhandledrejection", (e) => log("rejection: " + (e.reason && e.reason.stack ? e.reason.stack.slice(0, 400) : e.reason)));

function setUi(patch) {
  ui = { ...ui, ...patch };
  if (listener) listener(ui);
}

function scene() {
  return { elements: api.getSceneElementsIncludingDeleted(), files: api.getFiles() };
}

// While any of these is set the person is in the middle of one action.
function inGesture(state) {
  return !!(
    state.newElement ||
    state.resizingElement ||
    state.multiElement ||
    state.editingTextElement ||
    state.isCropping ||
    state.selectedElementsAreBeingDragged ||
    state.isResizing ||
    state.isRotating ||
    (state.selectedLinearElement && state.selectedLinearElement.isDragging)
  );
}

function run(effects) {
  for (const effect of effects) {
    try {
      switch (effect.kind) {
        case "post":
          post(effect.message);
          break;
        case "load":
          setUi({ error: null });
          if (!api) {
            setUi({ initial: { elements: effect.elements, files: effect.files, appState: effect.appState } });
          } else {
            api.addFiles(Object.values(effect.files));
            api.updateScene({ elements: effect.elements, captureUpdate: CaptureUpdateAction.NEVER });
            api.history.clear();
          }
          break;
        case "scene":
          api.updateScene({ elements: effect.elements, captureUpdate: CaptureUpdateAction.NEVER });
          api.history.clear();
          break;
        case "files":
          api.addFiles(effect.files);
          break;
        case "log":
          log(effect.message);
          break;
        case "notice":
          clearTimeout(noticeTimer);
          setUi({ notice: effect.message });
          noticeTimer = setTimeout(() => setUi({ notice: null }), 6000);
          break;
        case "error":
          setUi({ error: effect.error });
          break;
        case "theme":
          applyTheme(effect);
          break;
      }
    } catch (error) {
      log("could not apply " + effect.kind + ": " + (error && error.message ? error.message : error));
    }
  }
}

function applyTheme(effect) {
  const root = document.documentElement;
  for (const [name, value] of Object.entries(effect.vars)) root.style.setProperty("--margin-" + name, value);
  root.style.colorScheme = effect.mode;
  setUi({ theme: effect.mode });
}

// A change that arrives before Excalidraw is ready. The model has already taken it into its text, so
// the effects it returned are dropped and the first view is made from the text as it is.
function onEarly(_effects) {
  run(model.load());
}

// What Margin sends.
function receive(message) {
  try {
    switch (message.t) {
      case "init":
        run(model.theme(message.theme));
        run(model.init(message.text, message.version));
        break;
      case "changed":
        if (api) run(model.changed(message.changes, message.version, scene()));
        else onEarly(model.changed(message.changes, message.version, { elements: [], files: {} }));
        break;
      case "rebase":
        if (api) run(model.rebase(message.text, message.version, scene()));
        else onEarly(model.rebase(message.text, message.version, { elements: [], files: {} }));
        break;
      case "theme":
        run(model.theme(message.theme));
        break;
    }
  } catch (error) {
    log("could not handle " + message.t + ": " + (error && error.stack ? error.stack : error));
  }
}

function onChange(_elements, appState) {
  if (!api) return;
  try {
    run(model.update(scene(), inGesture(appState)));
  } catch (error) {
    log("could not follow a change: " + (error && error.stack ? error.stack : error));
  }
}

function onLinkOpen(element, event) {
  event.preventDefault();
  if (element.link) post({ t: "open", url: element.link });
}

// Excalidraw takes undo and redo itself. Stopping the event before it gets there, without
// preventDefault, lets the web view report the key unhandled, so Margin's Edit menu sends Undo or
// Redo to the text, and the text answers with `changed`.
window.addEventListener(
  "keydown",
  (event) => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    const key = event.key.toLowerCase();
    if (key === "z" || key === "y") event.stopImmediatePropagation();
  },
  true,
);

// The file has no view of its own (scroll and zoom are not in it), so the first view shows all of
// it. A tab opened in the background has no real size yet, so this waits for the first size a
// person can see, and fits once.
function fitOnce() {
  let done = false;
  const fit = () => {
    if (done || !api || document.documentElement.clientWidth < 400) return;
    done = true;
    observer.disconnect();
    // Excalidraw reads its own size on resize too; let it do that first.
    setTimeout(() => {
      const elements = api.getSceneElements();
      if (elements.length) api.scrollToContent(elements, { fitToViewport: true, viewportZoomFactor: 0.9, animate: false });
    }, 100);
  };
  const observer = new ResizeObserver(fit);
  observer.observe(document.documentElement);
  fit();
}

function ErrorView({ error }) {
  return (
    <div id="margin-error" role="alert">
      <h1>This file is not an Excalidraw drawing Margin can show</h1>
      <p>{error.message}.</p>
      <p className="where">
        Line {error.line}, column {error.column}
      </p>
      <p className="hint">Open Source (View, Show Excalidraw Source, or ⌥⌘U) to fix the text. The drawing shows again when it reads.</p>
    </div>
  );
}

function App() {
  const [state, setState] = useState(ui);
  useEffect(() => {
    listener = setState;
    return () => {
      listener = null;
    };
  }, []);
  if (!state.initial) return state.error ? <ErrorView error={state.error} /> : null;
  return (
    <div style={{ position: "fixed", inset: 0 }}>
      <Excalidraw
        excalidrawAPI={(a) => {
          api = a;
          // Set only in the build the probes use (EXCALIDRAW_TEST_HOOKS=1 build.sh); the shipped bundle has none.
          if (__TEST_HOOKS__) window.__excalidraw = a;
          fitOnce();
        }}
        initialData={state.initial}
        onChange={onChange}
        onLinkOpen={onLinkOpen}
        theme={state.theme}
        autoFocus
        aiEnabled={false}
        UIOptions={{
          canvasActions: { loadScene: false, saveToActiveFile: false, export: false, saveAsImage: false, toggleTheme: false, changeViewBackgroundColor: false },
        }}
      >
        <MainMenu>
          <MainMenu.DefaultItems.SearchMenu />
          <MainMenu.DefaultItems.ClearCanvas />
        </MainMenu>
      </Excalidraw>
      {state.error ? <ErrorView error={state.error} /> : null}
      {state.notice ? (
        <div id="margin-notice" role="status">
          {state.notice}
        </div>
      ) : null}
    </div>
  );
}

createRoot(document.getElementById("root")).render(<App />);
window.margin.receive = receive;
window.margin.flush();
post({ t: "ready" });
