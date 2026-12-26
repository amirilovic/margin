// Runs before the editor's own bootstrap reads the page's address. The editor takes its settings
// from the query, so they are set here without a navigation: it works offline, keeps nothing in
// the browser, and has no file menu, storage, sign-in or splash. The page is Margin's: the
// text of the file is Margin's, and so are saving and undo.
history.replaceState(
  null,
  "",
  "?" +
    [
      "offline=1",
      "stealth=1",
      "local=1",
      "lang=en",
      "pwa=0",
      "splash=0",
      "ui=kennedy",
      "noFileMenu=1",
      "noSaveBtn=1",
      "noExitBtn=1",
      "gapi=0",
      "db=0",
      "od=0",
      "gh=0",
      "gl=0",
      "tr=0",
      "mode=device",
      "drafts=0",
      "picker=0",
      "plugins=0",
      "math=0",
    ].join("&"),
);
