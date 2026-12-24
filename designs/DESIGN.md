# Margin design system

These designs are HTML mockups of the look. They are not GPUI components. The values below are what the Rust side should turn into a GPUI theme.

The neutral colours come from AppKit values measured on macOS 26.5, in light and dark. Layout density follows Zed: a 13 px UI font, 28 px rows, hairline borders and no shadows inside the window.

## Model

The editor protocol, and what every editor must implement, is in `PROTOCOL.md`.


One tab is one file, and one file has one chat per agent. The composer's dropdown chooses which chat shows. There is no folder view, no file tree and no chat history. The tabs sit in the title bar next to the window controls. Below the tabs is the editor, with the file's chat in the left margin by default; Settings › Chat can move it to the right. Each tab has its own chat, so switching tabs switches the chat. There is no status bar. Extensions open as a dialog, because they are not a file.

Agent edits apply immediately. No editor shows a diff, a proposal or Accept and Reject buttons. Each edit becomes one step in the file's history. The chat shows what changed with an Undo button, and the history popover (clock icon in the title bar, ⌘Y) lists every step by the user or the agent, with Undo on the latest agent step and Restore on every earlier version, including the opened one. Restore records a new step, so no version is lost.

Editors for most formats are the ArtCraft apps (GridCraft, WordCraft, DeckCraft, PhotoCraft, VectorCraft, PdfCraft and others from storytold), hosted inside Margin with their own toolbars and panels. Screens 02, 04, 06, 07 and 08 use cropped screenshots of the real apps from each repo's `docs/images`. Margin draws only the title bar with tabs, the chat margin, the context marker and its own dialogs. Markdown and code are Margin's built-in editors. Screen 10 is a `.blend` viewer, not a full editor. Margin draws the object list, the inspector and the viewport. You can orbit the view and select objects, and "Open in Blender" opens the file for full editing. The viewport image is cropped from the render panel of "Blender 4.3.2 screenshot.png" on Wikimedia Commons, released under CC0.

## Colour

Every surface and text colour exists in light and dark. Names are what the theme struct should call them.

| Token | Light | Dark | Use |
|---|---|---|---|
| `bg-editor` | `#ffffff` | `#1e1e1e` | Editor canvas, chat transcript |
| `bg-panel` | `#f6f6f6` | `#232325` | Chat composer, sheet headers |
| `bg-titlebar` | `#ececec` | `#2a2a2c` | Title bar, which holds the tabs |
| `bg-elevated` | `#fbfbfb` | `#2b2b2d` | Popovers, dialogs |
| `fill` | `rgb(0 0 0 / .06)` | `rgb(255 255 255 / .07)` | Hover, quiet buttons, chips |
| `fill-strong` | `rgb(0 0 0 / .10)` | `rgb(255 255 255 / .12)` | Pressed, selected row in an unfocused list |
| `border` | `rgb(0 0 0 / .10)` | `rgb(255 255 255 / .10)` | Hairlines between panes |
| `border-strong` | `rgb(0 0 0 / .16)` | `rgb(255 255 255 / .16)` | Inputs, popover outline |
| `text` | `rgb(0 0 0 / .85)` | `rgb(255 255 255 / .85)` | Body |
| `text-2` | `rgb(0 0 0 / .50)` | `rgb(255 255 255 / .55)` | Labels, metadata |
| `text-3` | `rgb(0 0 0 / .30)` | `rgb(255 255 255 / .28)` | Placeholders, disabled, key hints |
| `accent` | `#007aff` | `#0a84ff` | Focus ring, primary button |
| `accent-text` | `#0068da` | `#419cff` | Links, accent text on a tinted fill |
| `selection` | `rgb(0 122 255 / .18)` | `rgb(10 132 255 / .30)` | Text and cell selection in an editor |
| `context` | `rgb(0 122 255 / .14)` | `rgb(10 132 255 / .24)` | A range the chat refers to (outline and text `accent`) |
| `ok` | `#1a7f37` | `#5bd17a` | Done marks on tool steps, passing tests |
| `danger` | `#c9302c` | `#ff7b72` | Errors |
| `warn` | `#b25e00` | `#ffb340` | Needs sign-in, needs attention |

The context chip uses the accent blue, the same colour as the selection it comes from, so Margin adds no colour of its own to the macOS palette.

## Type

System fonts only. GPUI renders these through Core Text.

| Token | Font | Size / line height | Weight |
|---|---|---|---|
| `ui` | SF Pro (`-apple-system`) | 13 / 18 | 400, 500 for active items |
| `chat` | SF Pro | 14 / 21 | 400, messages in the chat and the chat input |
| `ui-small` | SF Pro | 12 / 16 | 400 |
| `ui-tiny` | SF Pro | 11 / 14 | 500, used for section labels in sentence case |
| `title` | SF Pro | 15 / 20 | 600, dialog and empty-state headings |
| `display` | SF Pro | 22 / 28 | 600, first launch only |
| `mono` | SF Mono (`ui-monospace`) | 12.5 / 20 | 400, code, cell values, key hints |
| `prose` | SF Pro | 14 / 21 | 400, Markdown body in the editor, the same size as `chat` |
| `code` | SF Mono (`ui-monospace`) | 14 / 21 | 400, source in the code and plain text editors, the same size as `chat` |

Labels are sentence case everywhere: "Open file", "Make this the default", never "Open File".

## Spacing and size

A 4 px grid: 2, 4, 6, 8, 12, 16, 24, 32.

| Token | Value |
|---|---|
| Title bar and tab height | 38 |
| Row height (lists, sheet rows) | 26 |
| Start screen recent file rows | 51 (two lines, including the 1 px divider). Key hints inside a button have no outline. |
| Control height | 26, small 22 |
| Chat margin width | 400 (resizable, 320 to 560) |
| Radius | 4 chips and cells, 6 controls, 8 cards and popovers, 12 dialogs |
| Popover shadow | `0 12px 32px rgb(0 0 0 / .18)` light, `/ .50` dark. The only shadow in the app. |

## Components

- Pane borders are 1 px `border`. No gaps or cards between panes.
- Tabs are the only navigation. Each tab is a pill 26 px high with a 6 px radius, centred in the 38 px title bar, 4 px from the next one. It has 8 px of padding on the left and 6 px on the right, and 7 px between the file icon, the name and the close slot. There are no dividers, no outline and no line under or over a tab. The active tab has the `fill-strong` background and a `text` name in weight 500. An inactive tab has no background and a `text-2` name, also in weight 500, and gets `fill` under the pointer. The close slot is always a 16 px box, so a tab never changes width. It shows the close button on the active tab and on the tab under the pointer, and the unsaved dot on a tab with unsaved changes. A name is at most 200 px wide and is cut in the middle with `…`, so the start and the extension stay visible. When the tabs do not fit, a tab's width comes from its name at weight 500 in both states, so switching tabs moves nothing. Inactive tabs shrink down to 120 px, or to their own width if that is smaller, and the active tab keeps its width. When they still do not fit, the row scrolls sideways with a 24 px fade at each edge that hides tabs. Switching tabs scrolls the active tab into view. The + button sits after the last tab and stays at the end of the row when the tabs scroll.
- The chat has no header, and the transcript does not name the agent above its replies. The agent and model dropdown sits in the composer's footer and opens the agent picker. Changing the agent shows that agent's chat for this file, or an empty chat when it has none. Switching back shows the earlier messages and resumes that agent's session.
- The agent picker (`18-agent-picker.png`) opens above the composer from its top left corner, 6 px over it, as wide as the composer and 288 px high, on `bg-elevated` with a 1 px `border-strong` outline, radius 8 and the popover shadow. The agents are in a 144 px column on the left, and the chat's agent has a `fill-strong` row. The chat's agent's models are on the right under a filter field that reads "Filter N models" and shows "M of N" once it has text, with the `accent` outline. The current model has a check in `accent-text` and medium weight, and the highlight is a `selection` row. A 5 px `text-3` scrollbar shows when the models scroll. The footer has "Agent settings…" on the left and "← → switch list" on the right. Left and Right switch lists while the filter is empty and move the filter's cursor otherwise. Typing goes to the filter from either list. Up and Down stay in one list, and Down from the last row goes to "Agent settings…". Picking an agent shows its chat and keeps the picker open, picking a model closes it, and Esc clears the filter before it closes the picker. While a reply runs the other agents are at 40 % opacity with "Stop the reply to change the agent." under them, and a model can still be picked. Below 340 px the agent column shows tiles only. The composer's agent button shows the tile, the agent name, the model name and a chevron, and shortens the model name first, then the agent name.
- The composer shows one context chip: the person's current selection, in the `context` colour with the selection's label from the editor protocol (`Budget!F5:F14`, `Lines 14–18`, `Path · moon`). There is no chip for the file: the chat always refers to the file open in the tab.
- Selecting text in any message (the person's or the agent's) shows an "Ask about this" button next to the selection. Clicking it puts a quiet quote chip (`fill`, radius 4, the first line cut at 40 characters, in quotation marks, with a remove button) above the composer input and focuses the input. The quote goes to the agent as context, shows above the text of the sent message (a white bar and text on the accent bubble, clipped at 300 characters and three lines) and stays in the saved chat. Right-clicking a message offers "Ask about selection" and "Copy", which use the whole message when nothing in it is selected.
- The person's messages are right-aligned bubbles in `accent` with white text, radius 8 except the lower-right corner, which is square. A context chip inside a bubble is drawn in white so it stays visible on the accent.
- Links in the agent's replies open by kind. A file opens in a tab, a folder opens in Finder, and any other URL opens with the system. Relative paths resolve against the file's folder, which is the agent's working directory, and a `:line` or `#L12` suffix is dropped. A code span that names an existing file or folder, such as `src/main.rs:12`, is drawn as a link too.
- A message sent while the agent works goes into the running turn when the agent supports steering, and shows in the transcript where the agent received it. Otherwise it waits as a row above the composer (`fill` on `bg-panel`, radius 6, 12.5 px, with Edit and Remove) and runs as its own turn when the turn ends. Stop always shows during a turn, and Send sits before it when the composer has something to send.
- Stop puts undelivered queue rows back in the composer. After an error the queue shows "Paused after the error." in `text-3` with Resume, and rows wait with "Sent after you answer" while a permission request is open.
- A finished edit appears in the chat as one card: what was edited, its size, where it was saved, and History and Undo (⌘Z) buttons.
- Margin draws nothing on top of the editor. The selection the chat refers to shows only as the chip in the composer; the editor keeps its own selection look.
- Key hints are `mono` 11 px in `text-3` with a 1 px `border-strong` outline and a radius of 4.
- Buttons: primary is `accent` fill with white text, secondary is `fill` with `text`, both 26 px high with 10 px side padding.
- The start screen (`17-start-screen.png`) is a 720 px column, centred with a 32 px side margin, shown when no tab is open. The header has the logo, "Open a file" with one line under it, and the New file and Open file buttons. Below it come the filter, the type chips with a count each (All first), and a bordered `border` card of 51 px two-line rows (badge, name, folder, and the opened time on the right) with the first row highlighted in `selection`. The footer is 44 px with a line on top, the drop hint on the left and "Settings ⌘," on the right. With no recent files the card is a dashed 320 px drop area with four badges, a title and two lines of help, and the footer shows only Settings.
- A message that came from outside the window (the CLI) has a caption above its bubble: "From <sender>", 11 px, `text-2`, right-aligned with the bubble, 3 px above it. A message the person typed has no caption.
- The banners under the title bar (changed on disk, no longer on disk, recovered changes) are 36 px high, `bg-panel`, with a 1 px `border` line under them, and 12.5 px text in `text`. The recovered note says "<name> has recovered changes." and, in `text-2`, "Margin closed before you saved them." On the right it has Revert to saved (secondary), which asks "Revert to the saved file?" with Revert and Cancel before it throws the changes away, and Keep (ghost), which hides the note and leaves the tab dirty. An untitled tab has only Keep. It shows only when neither of the other two banners shows: a file that changed on disk while Margin was closed gets the "changed on disk" banner, whose Reload is the way back to the saved file.
