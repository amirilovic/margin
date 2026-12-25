# Margin help

Margin edits one file per tab, and each file has its own chat with a coding agent beside it.

## Files

- Open a file with File › Open… (⌘O), by dropping it on the window, or with Finder's Open With › Margin.
- File › New File… (⌘N) or the "+" after the last tab makes a new file. Types that need an extension are under "More"; choosing one installs the extension first.
- A file type that needs an extension shows an install card in its tab. Install downloads the extension from Margin's catalog and opens the file with it.
- Margin › Remove extension… removes an installed extension. Its files show the install card again.
- Margin › Install margin command… puts `margin` in `~/.local/bin`, so `margin notes.md` and `margin list` work in a new terminal window. It tells you when that folder is not on your PATH and what to add.

## The chat

- Ask the agent about the file in the chat beside it. Select something in the file to add it to the prompt.
- The agent's edits apply at once and are saved after its turn. The Edited card's Undo, or ⌘Z right after the turn, takes the whole turn back; ⇧⌘Z puts it back.
- History (⌘Y) lists every step by you or the agent, with Undo per step.
- View › Hide Chat gives the file the whole window.

## Keys

| Keys | Does |
|---|---|
| ⌘N, ⌘O, ⌘S, ⇧⌘S, ⌘W | New file, open, save, save as, close tab |
| ⌘1 to ⌘9, ⌃⇥, ⌃⇧⇥ | Switch tabs |
| ⌘Y | History |
| ⌘Z, ⇧⌘Z | Undo and redo in the focused editor, or the last agent turn right after it |
| ⌘F, ⌘G, ⇧⌘G | Find, find next, find previous |
| ⌃⌘F | Full screen |
