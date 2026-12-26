// Runs before the page's bundle. Excalidraw reads both at load: the folder its fonts are in, and
// the `source` it writes into a file it saves (Margin writes "margin" into a new file).
window.EXCALIDRAW_ASSET_PATH = new URL("./dist/", location.href).href;
window.EXCALIDRAW_EXPORT_SOURCE = "margin";
