//! Offscreen screenshots for evidence, built only with the `capture` feature.
//!
//! `MARGIN_CAPTURE` holds steps separated by `;`:
//!
//! - `wait:<ms>` waits.
//! - `type:<text>` types into the active editor at the caret (`\n` is a newline).
//! - `action:<save|close|new|tab1|tab2|tab3>` runs a command.
//! - `write:<path>=<text>` writes a file on disk, as another program would.
//! - `copy:<from>=<to>` copies a file, to keep what was on disk at that step.
//! - `prompt:<text>` sends a prompt in the active tab's chat.
//! - `alert:<message>|<detail>` opens an alert with exactly that text (`\n` is a line break) and
//!   an OK button, without fitting it to the box. The Linux alert evidence uses it to measure the
//!   longest line that fits. `alertfit:<message>|<detail>` does the same through the path every
//!   alert of Margin takes, which fits the text to the box.
//! - `idle` waits until the active chat's turn ends (at most 3 minutes).
//! - `select:<start>..<end>` selects a byte range in the active editor.
//! - `picker` and `history` open the agent picker and the history popover.
//! - `undo` undoes the active chat's last agent turn, like the Edited card.
//! - `shot:<png>` renders the window offscreen to a PNG.
//! - `changed` waits until the active text editor's text changes (at most 3 minutes).
//! - `mdtype:<text>` types into the rendered blocks view as the keyboard does (`\n` is
//!   Return); `mdcaret:<offset>` and `mdselect:<anchor>..<head>` place its caret by source
//!   byte offset. `action:source` toggles the source. `mdcode:<block>` (or `mdcode:d<k>` for
//!   the kth diagram) presses a diagram's Code button; `mdkey:escape` presses Esc in the view. `mdexpand:<block>` presses
//!   Expand; `mdzoom:<percent>` and `mdpan:<dx>,<dy>` zoom and pan the expanded diagram.
//! - `mem:<label>` appends one JSON line to the file in `MARGIN_MEM_OUT`: the label, the
//!   process's phys_footprint and RSS in bytes, and the active blocks view's diagram cache
//!   bytes and entries. It also saves `footprint` and `vmmap --summary` output for the process
//!   to `<MARGIN_MEM_OUT>.d/<label>.footprint.txt` and `.vmmap.txt`.
//! - `scrollcpu:<label>,<n>,<dy>` scrolls the blocks view `n` times by `dy` points at window
//!   point 700, 450, drawing a frame after each and timing that draw (layout, paint, no GPU
//!   wait). It appends `{label, n, p50_ms, p95_ms, max_ms}` to `MARGIN_MEM_OUT`.
//! - `keylat:<label>,<n>[,<key>[,<every ms>[,<bound ms>]]]` types `n` keys into the active tab, one every
//!   `every` ms (default 50), and times each from the key to the frame it shows in. A text tab
//!   gets the letter `x` (in the rendered blocks view when it shows), drawn at once, which
//!   times layout and paint. An extension editor gets `key` (default `right`) and the step
//!   waits for the next frame its process sends, up to 500 ms. It appends
//!   `{label, n, p50_ms, p95_ms, max_ms, over}` to `MARGIN_MEM_OUT`. `over` lists each frame
//!   slower than `bound` ms (default 30) as `[start, end]` in wall-clock ms since the Unix
//!   epoch, to match against the editor's `encode job start/end` log lines. Recovery copies are on, as in
//!   use, so it measures what they cost while typing.
//! - `renamefield` opens the name field in the active tab, as Rename… in its menu does, and
//!   `rename:<name>` renames the active tab's file to `<name>`.
//! - `settings:<appearance|chat|extensions>` opens Settings at that section; `closesettings`
//!   closes it.
//! - Settings › Extensions: `extinstall:<id>` presses Install or Update in its row,
//!   `extcancel:<id>` cancels it, `updateall` presses Update all, `extremove:<id>` presses
//!   Remove and `extconfirm` answers the remove prompt. `throttle:<bytes per second>` slows
//!   downloads so a shot can show one running, `catalog:<url>` reads the catalog from another
//!   URL, and `opens:<ext>=<editor id>` chooses an editor in "Opens with".
//! - Set up Pi dialog: `pi:open` opens it (over Settings when Settings is open), `pi:close`
//!   closes it, `pi:key` presses "Use an API key", `pi:provider=<openai|anthropic|custom>` and
//!   `pi:format=<openai|anthropic>` pick the tabs, `pi:fill=<endpoint>|<model>|<key>` fills the
//!   fields, and `pi:state=<notinstalled|installing,<done>,<total>|failed,<reason>|installed|
//!   signingin[,<url>]|notaccepted,<message>|ready>` puts the setup service in that state without
//!   running anything.
//! - `update:<manifest path>` checks that signed manifest soon after, with the test key
//!   (build with `update-test-key`), so a shot can show the banner.
//! - `set:<key>=<value>` changes a setting as the dialog does: `theme`, `chat_side`,
//!   `text_size`, `accent`, `default_agent` or `default_model`.
//! - `addagent:<name>|<command>|<args>|<env>` opens Add agent, fills it and presses Check and
//!   add; `sheetwait` waits until the check ended (at most 20 s).
//! - `menufilter:<text>` types into the agent menu's model filter.
//! - `draft:<text>` puts text in the active chat's composer and focuses it.
//! - `clipset:<text>` puts the text on Margin's own clipboard (`\n` is a newline), as a copy in
//!   Margin does. `clipout:<path>` writes the clipboard's text to the file, `composerout:<path>`
//!   writes the active chat composer's text to it. They show a copy and paste between Margin and
//!   an extension editor, which reads and writes the clipboard through Margin on Linux.
//! - `pastetext:<label>,<file>` pastes the file's text into the active chat's composer as a
//!   paste does: through `ChatPanel::paste`, and when that does not take it, inserted as the
//!   input would. It then draws a frame and appends `{label, paste_ms, frame_ms}` to
//!   `MARGIN_MEM_OUT`.
//! - `slash:<query>` puts `/<query>` in the composer and focuses it, which opens the `/` menu.
//! - `resize:<width>,<height>` resizes the window's content to that many points.
//! - `filter:<text>` sets the start screen's recent files filter, as typing in it does.
//! - `zoom:<percent>` sets the window zoom, as ⌘+ and ⌘− do, and draws the frames that apply it.
//! - `frame` draws the frames a window on screen would draw next, for example after `key:cmd-=`.
//! - (macOS only) `nsclick:<x>,<y>` clicks through AppKit at window point x, y (points from the top left),
//!   so the platform layer converts the position as it does for a real click; `nsdrag:<x1>,<y1>,
//!   <x2>,<y2>` drags with the button down the same way.
//!
//! Board (extension editor) steps act on the active tab's extension view and go through the
//! same GPUI handlers real input takes (`Window::dispatch_event` and the input handler):
//!
//! - `bwait` draws the window until the active tab's editor showed its first frame (at most
//!   30 s).
//! - `click:<x>,<y>`, `dclick:<x>,<y>` and `drag:<x1>,<y1>,<x2>,<y2>` in view points.
//! - `key:<keystroke>` presses and releases a key, for example `escape` or `cmd-a`.
//! - `mark:<text>` and `commit:<text>` are AppKit's `setMarkedText:` and `insertText:`.
//! - `surface:<png>` writes the frame on screen (the IOSurface) as a PNG.
//! - `open:<path>` opens a file in a tab.
//! - `drop:<x>,<y>,<path>|<path>…` drops files from Finder at window point x, y.
//! - `panelanswer:<path>|<path>…` answers the next file panel an extension asks for with these
//!   paths instead of showing AppKit's (a script cannot click inside a real panel without
//!   accessibility access); `panelanswer:` with nothing shows real panels again.
//! - `sheetok:<name>` ends the file panel shown as a sheet on the window as its default button
//!   does, after typing `<name>` into a save panel's name field. `sheetcancel` ends it as
//!   Cancel does.
//! - `install:<id>` presses Install on the card for extension `id`; `remove:<id>` removes it, as
//!   "Remove extension…" does once its alert is answered; `iwait` waits until no install runs.
//! - `menus:<json>` writes the menu bar and which of its items the focused view enables.
//! - `action:<name>` also takes `undo`, `redo`, `copy`, `paste`, `selectall` and `hidechat`, as
//!   the menu items dispatch them.
//! - `moremenu` opens the "+" menu's "More" submenu.
//! - `create:<label>` chooses the "+" menu's type `label`, which opens an untitled tab of it.
//! - `saveto:<path>` saves the active untitled tab as if the Save panel answered `path`;
//!   `saveto-cancel` as if it was cancelled.
//! - `kill` ends the editor's process; `restart` presses Restart.
//! - `state:<json>` writes the window's tabs, dirty marks, selections and chat chips.
//! - `preview:<json>` writes the active tab's media view: kind, player and zoom.
//! - `seek:<seconds>` seeks the active preview's player; `vframe:<png>` writes its video frame.
//! - `play` toggles the active preview's playback and `mute` its sound, as the bar's buttons do.
//! - `rclick:<x>,<y>` right-clicks at window point x, y.
//! - `scroll:<x>,<y>,<dx>,<dy>[,cmd]` and `pinch:<x>,<y>,<delta>` at window point x, y. `click`
//!   and `drag` also take window points when the active tab has no extension editor.
//! - `quit` quits.
//!
//! Page editor steps act on the active tab's rendered page:
//!
//! - `web:<json>` runs the inspector command `json` in the user's frame, for example
//!   `web:{"click":"h2"}`, `web:{"click":"p.lede","double":true}`, `web:{"type":"New text"}` or
//!   `web:{"key":"Delete"}`. It goes through the same messages a real click sends.
//! - `webjs:<js>` runs `js` in the extension's page; `webframejs:<js>` runs it in the user's
//!   frame, in the inspector's world.
//! - `webwait` waits until the page finished loading (at most 10 s).
//! - `mode:<rendered|source>` switches the tab's mode, as the title bar's switch does.
//! - `expectmode:<rendered|source|preview>` fails the capture unless the tab is in that mode, and
//!   logs `capture mode is <mode>` when it is. `expectstopped:<true|false>` does the same for the
//!   page's stopped state (the "page stopped" banner with Reload), logging
//!   `capture page stopped is <state>`.
//! - `reloadifstopped` presses the "page stopped" banner's Reload as its button does, only when
//!   the page is still stopped (a click that did not register leaves it so), and logs
//!   `capture pressed Reload because the click did not`.
//! - `shot` pastes WebKit's snapshot of the page where GPUI leaves it a hole: the page is a
//!   native view composited beneath GPUI's layer, so `render_to_image` alone shows it empty.
//!
//! Rendering goes through `Window::render_to_image`, so it works while the
//! screen is locked or the window is covered.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, WeakEntity};

use crate::workspace::{
    ActivateTab1, ActivateTab2, ActivateTab3, CloseTab, MarginWindow, NewDefaultFile, NewFile, Save,
};

pub fn start(steps: String, view: WeakEntity<MarginWindow>, window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        if let Err(err) = run(&steps, &view, window, cx).await {
            log::error!("capture failed: {err:#}");
        }
    })
    .detach();
}

async fn run(
    steps: &str,
    view: &WeakEntity<MarginWindow>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<()> {
    // Let the first frame and the syntax highlighter settle.
    cx.background_executor()
        .timer(Duration::from_millis(800))
        .await;
    for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (verb, arg) = step.split_once(':').unwrap_or((step, ""));
        log::info!("capture step {verb}");
        match verb {
            "wait" => {
                let ms: u64 = arg.parse().context("wait needs milliseconds")?;
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
            }
            "type" => {
                let text = arg.replace("\\n", "\n");
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        if let Some(editor) = this.active_text_editor() {
                            let state = editor.read(cx).state().clone();
                            state.update(cx, |state, cx| state.insert(text, window, cx));
                        }
                    })
                })??;
            }
            "action" => {
                let action: Box<dyn gpui::Action> = match arg {
                    "save" => Box::new(Save),
                    "close" => Box::new(CloseTab),
                    "new" => Box::new(NewDefaultFile),
                    "newfile" => Box::new(NewFile),
                    "tab1" => Box::new(ActivateTab1),
                    "tab2" => Box::new(ActivateTab2),
                    "tab3" => Box::new(ActivateTab3),
                    "undo" => Box::new(gpui_component::input::Undo),
                    "redo" => Box::new(gpui_component::input::Redo),
                    "copy" => Box::new(crate::menus::Copy),
                    "paste" => Box::new(gpui_component::input::Paste),
                    "selectall" => Box::new(gpui_component::input::SelectAll),
                    "end" => Box::new(gpui_component::input::MoveToEnd),
                    "hidechat" => Box::new(crate::menus::ToggleChat),
                    "source" => Box::new(crate::workspace::ToggleSource),
                    "installcommand" => Box::new(crate::workspace::InstallCommand),
                    "applicationsmenu" => Box::new(crate::workspace::AddToApplicationsMenu),
                    other => return Err(anyhow!("unknown action {other}")),
                };
                cx.update_window(window, move |_, window, cx| {
                    window.dispatch_action(action, cx)
                })?;
            }
            "alert" | "alertfit" => {
                let fitted = verb == "alertfit";
                let (message, detail) = arg.split_once('|').unwrap_or((arg, ""));
                let message = message.replace("\\n", "\n");
                let detail = detail.replace("\\n", "\n");
                cx.update_window(window, move |_, window, cx| {
                    let detail = (!detail.is_empty()).then_some(detail.as_str());
                    if fitted {
                        drop(crate::alert::prompt(
                            window,
                            gpui::PromptLevel::Warning,
                            &message,
                            detail,
                            &["OK"],
                            cx,
                        ));
                    } else {
                        drop(window.prompt(gpui::PromptLevel::Info, &message, detail, &["OK"], cx));
                    }
                })?;
            }
            "prompt" => {
                let text = arg.replace("\\n", "\n");
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| {
                            chat.set_draft(&text, window, cx);
                            chat.send(window, cx);
                        });
                    }
                })?;
            }
            "idle" => {
                let started = std::time::Instant::now();
                loop {
                    let view = view.clone();
                    let running = cx.update_window(window, move |_, _, cx| {
                        view.read_with(cx, |this, cx| {
                            this.active_chat().is_some_and(|c| c.read(cx).is_running())
                        })
                        .unwrap_or(false)
                    })?;
                    if !running || started.elapsed() > Duration::from_secs(180) {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            }
            "select" => {
                let (start, end) = arg
                    .split_once("..")
                    .context("select needs <start>..<end>")?;
                let range: std::ops::Range<usize> = start.parse()?..end.parse()?;
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        if let Some(editor) = this.active_text_editor() {
                            let state = editor.read(cx).state().clone();
                            state.update(cx, |state, cx| {
                                state.set_selected_range(range, cx);
                                state.focus(window, cx);
                            });
                        }
                    })
                })??;
            }
            "picker" | "history" | "undo" => {
                let verb = verb.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| match verb.as_str() {
                            "picker" => chat.toggle_picker(window, cx),
                            "history" => chat.toggle_history(cx),
                            _ => {
                                let entry = chat.items().iter().rev().find_map(|i| match i {
                                    crate::chat::ChatItem::Edited { entry_id, .. } => {
                                        Some(entry_id.clone())
                                    }
                                    _ => None,
                                });
                                chat.undo(entry, cx);
                            }
                        });
                    }
                })?;
            }
            "attach" | "pasteimg" => {
                // `attach:a,b` attaches files as the paperclip would; `pasteimg:x.png`
                // pastes that image into the composer, as ⌘V with a screenshot would.
                let verb = verb.to_string();
                let arg = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| {
                            if verb == "attach" {
                                let paths = arg.split(',').map(std::path::PathBuf::from).collect();
                                chat.attach_paths(paths, cx);
                            } else if let Ok(bytes) = std::fs::read(&arg) {
                                let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes);
                                chat.paste(&gpui::ClipboardItem::new_image(&image), cx);
                            }
                        });
                    }
                })?;
            }
            "toolgroup" | "toolcall" => {
                // Expands the last tool group, or the call `arg` (from 0) inside it.
                let toggle_call = (verb == "toolcall")
                    .then(|| arg.parse::<usize>())
                    .transpose()?;
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| {
                            let Some(start) = chat.last_tool_group() else {
                                return;
                            };
                            match toggle_call {
                                Some(n) => chat.toggle_tool_call(start + n, cx),
                                None => chat.toggle_tool_group(start, cx),
                            }
                        });
                    }
                })?;
            }
            "web" | "webjs" | "webframejs" => {
                let html = active_page(view, window, cx)?.context("no rendered page")?;
                match verb {
                    "web" => cx.update(|cx| {
                        html.read(cx).eval_frame(&format!(
                            "window.__marginConfigure&&__marginConfigure({arg})"
                        ))
                    }),
                    "webframejs" => cx.update(|cx| html.read(cx).eval_frame(arg)),
                    _ => cx.update(|cx| html.read(cx).eval(arg)),
                }
            }
            "webwait" => {
                let started = std::time::Instant::now();
                while started.elapsed() < Duration::from_secs(10) {
                    let html = active_page(view, window, cx)?.context("no rendered page")?;
                    if !cx.update(|cx| html.read(cx).is_loading()) {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
            }
            "mode" => {
                let mode = match arg {
                    "preview" => crate::editors::ViewMode::Preview,
                    "rendered" | "edit" => crate::editors::ViewMode::Rendered,
                    _ => crate::editors::ViewMode::Source,
                };
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    if let Some(editor) = view
                        .read_with(cx, |this, _| this.active_text_editor())
                        .ok()
                        .flatten()
                    {
                        editor.update(cx, |editor, cx| editor.set_view_mode(mode, window, cx));
                    } else {
                        // A tab whose extension editor has a Preview takes Preview and Edit.
                        view.update(cx, |this, cx| {
                            this.show_active_surface_preview(
                                mode == crate::editors::ViewMode::Preview,
                                window,
                                cx,
                            )
                        });
                    }
                })?;
            }
            "reloadifstopped" => {
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let editor = view
                        .read_with(cx, |this, _| this.active_text_editor())
                        .ok()
                        .flatten();
                    if let Some(editor) = editor {
                        let stopped = editor
                            .read(cx)
                            .page()
                            .is_some_and(|p| p.read(cx).is_stopped());
                        if stopped {
                            log::info!("capture pressed Reload because the click did not");
                            editor.update(cx, |editor, cx| editor.reload_page(window, cx));
                        }
                    }
                })?;
            }
            "expectmode" | "expectstopped" => {
                let view = view.clone();
                let (mode, stopped) = cx
                    .update_window(window, move |_, _, cx| {
                        let editor = view
                            .read_with(cx, |this, _| this.active_text_editor())
                            .ok()
                            .flatten();
                        editor.map(|editor| {
                            let editor = editor.read(cx);
                            let stopped = editor.page().is_some_and(|p| p.read(cx).is_stopped());
                            (editor.view_mode(), stopped)
                        })
                    })?
                    .context("no text tab is active")?;
                if verb == "expectmode" {
                    let actual = match mode {
                        Some(crate::editors::ViewMode::Rendered) => "rendered",
                        Some(crate::editors::ViewMode::Preview) => "preview",
                        _ => "source",
                    };
                    if actual != arg {
                        return Err(anyhow!("expected the tab in {arg} mode, it is in {actual}"));
                    }
                    log::info!("capture mode is {actual}");
                } else {
                    if stopped.to_string() != arg {
                        return Err(anyhow!("expected page stopped {arg}, it is {stopped}"));
                    }
                    log::info!("capture page stopped is {stopped}");
                }
            }
            "rename" | "renamefield" => {
                // `renamefield` opens the name field in the active tab; `rename:<name>` types
                // `<name>` into it and presses Return.
                let name = (verb == "rename").then(|| arg.to_string());
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.capture_rename(name.as_deref(), window, cx)
                    })
                })??;
            }
            "settings" | "closesettings" => {
                let section = match arg {
                    "chat" => crate::settings_view::Section::Chat,
                    "extensions" => crate::settings_view::Section::Extensions,
                    "updates" => crate::settings_view::Section::Updates,
                    _ => crate::settings_view::Section::Appearance,
                };
                let close = verb == "closesettings";
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        if close {
                            this.close_settings(window, cx)
                        } else {
                            this.open_settings(section, window, cx)
                        }
                    })
                })??;
            }
            "pi" => {
                let arg = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    pi_step(&arg, &view, window, cx)
                })??;
            }
            "update" => {
                // Checks the manifest at this path through the test key, as a release build
                // would after start.
                let url = crate::extensions::catalog::file_url(std::path::Path::new(arg));
                cx.update(move |cx| {
                    let mut config = crate::update::Config::from_env();
                    config.url = url;
                    config.first_check = std::time::Duration::from_millis(50);
                    crate::update::Updates::install_with(cx, Some(config));
                });
            }
            "set" => {
                let (key, value) = arg.split_once('=').context("set needs <key>=<value>")?;
                let (key, value) = (key.to_string(), value.to_string());
                cx.update(move |cx| {
                    crate::settings::update(cx, |s| {
                        let quoted = serde_json::Value::from(value.clone());
                        let parsed = serde_json::from_str(&value).unwrap_or(quoted);
                        let mut map = s.to_map();
                        map.insert(key, parsed);
                        *s = crate::settings::Settings::from_map(map);
                    })
                });
            }
            "addagent" => {
                let parts: Vec<String> = arg.split('|').map(str::to_string).collect();
                let field = |ix: usize| parts.get(ix).cloned().unwrap_or_default();
                let (name, command, args, env) = (field(0), field(1), field(2), field(3));
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let dialog = view
                        .read_with(cx, |this, _| this.settings_dialog())
                        .ok()
                        .flatten();
                    if let Some(dialog) = dialog {
                        dialog.update(cx, |d, cx| {
                            d.open_sheet(None, window, cx);
                            d.fill_sheet(&name, &command, &args, &env, window, cx);
                            d.check_and_save(cx);
                        });
                    }
                })?;
            }
            "extinstall" | "extcancel" | "extremove" | "extconfirm" | "updateall" | "opens" => {
                let (verb, arg) = (verb.to_string(), arg.to_string());
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let dialog = view
                        .read_with(cx, |this, _| this.settings_dialog())
                        .ok()
                        .flatten()
                        .context("Settings is not open")?;
                    dialog.update(cx, |d, cx| match verb.as_str() {
                        "extinstall" => d.install_extension(&arg, cx),
                        "extcancel" => d.cancel_extension_install(&arg, cx),
                        "extremove" => d.request_remove_extension(&arg, cx),
                        "extconfirm" => d.confirm_remove(cx),
                        "updateall" => d.update_all_extensions(cx),
                        _ => {
                            if let Some((ext, editor)) = arg.split_once('=') {
                                d.set_opens_with(ext, editor, cx)
                            }
                        }
                    });
                    anyhow::Ok(())
                })??;
            }
            "throttle" => {
                let limit: u64 = arg.parse().context("throttle needs bytes per second")?;
                cx.update(|cx| {
                    crate::extensions::ExtensionHost::set_download_limit(
                        (limit > 0).then_some(limit),
                        cx,
                    )
                });
            }
            "catalog" => {
                let url = arg.to_string();
                cx.update(|cx| crate::extensions::ExtensionHost::set_catalog_url(&url, cx));
            }
            "sheetwait" => {
                let started = std::time::Instant::now();
                loop {
                    let view = view.clone();
                    let checking = cx.update_window(window, move |_, _, cx| {
                        view.read_with(cx, |this, cx| {
                            this.settings_dialog().is_some_and(|d| {
                                d.read(cx).sheet_status()
                                    == Some(&crate::settings_view::SheetStatus::Checking)
                            })
                        })
                        .unwrap_or(false)
                    })?;
                    if !checking || started.elapsed() > Duration::from_secs(20) {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            }
            "draft" => {
                let text = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| {
                            chat.set_draft(&text, window, cx);
                            chat.focus_composer(window, cx);
                        });
                    }
                })?;
            }
            "clipset" => {
                let text = arg.replace("\\n", "\n");
                cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
            }
            "clipout" => {
                let text = cx
                    .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
                    .unwrap_or_default();
                std::fs::write(arg, text).with_context(|| format!("writing {arg}"))?;
            }
            "composerout" => {
                let view = view.clone();
                let text = cx.update_window(window, move |_, _, cx| {
                    view.read_with(cx, |this, cx| {
                        this.active_chat()
                            .map(|chat| chat.read(cx).composer().read(cx).value().to_string())
                    })
                    .ok()
                    .flatten()
                })?;
                std::fs::write(arg, text.unwrap_or_default())
                    .with_context(|| format!("writing {arg}"))?;
            }
            "pastetext" => {
                let (label, file) = arg
                    .split_once(',')
                    .context("pastetext needs <label>,<file>")?;
                let text =
                    std::fs::read_to_string(file).with_context(|| format!("reading {file}"))?;
                let view = view.clone();
                let started = std::time::Instant::now();
                cx.update_window(window, move |_, window, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        let item = gpui::ClipboardItem::new_string(text.clone());
                        let taken = chat.update(cx, |chat, cx| chat.paste(&item, cx));
                        if !taken {
                            let composer = chat.read(cx).composer().clone();
                            composer.update(cx, |composer, cx| composer.insert(text, window, cx));
                        }
                    }
                })?;
                let paste_ms = started.elapsed().as_secs_f64() * 1000.;
                let started = std::time::Instant::now();
                draw_frame(window, cx)?;
                let frame_ms = started.elapsed().as_secs_f64() * 1000.;
                append_mem_line(&serde_json::json!({
                    "label": label, "paste_ms": paste_ms, "frame_ms": frame_ms,
                }))?;
            }
            "resize" => {
                let (w, h) = arg
                    .split_once(',')
                    .context("resize needs <width>,<height>")?;
                let size = gpui::size(
                    gpui::px(w.trim().parse().context("bad width")?),
                    gpui::px(h.trim().parse().context("bad height")?),
                );
                cx.update_window(window, move |_, window, _| window.resize(size))?;
            }
            "filter" => {
                let text = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| this.set_start_filter(&text, window, cx))
                        .ok();
                })?;
            }
            "menufilter" => {
                let text = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| chat.set_picker_filter(&text, cx));
                    }
                })?;
            }
            "copy" => {
                let (from, to) = arg.split_once('=').context("copy needs <from>=<to>")?;
                std::fs::copy(from, to).with_context(|| format!("copying {from}"))?;
            }
            "write" => {
                let (path, text) = arg.split_once('=').context("write needs <path>=<text>")?;
                std::fs::write(path, text.replace("\\n", "\n"))?;
            }
            "zoom" => {
                // `zoom:<percent>` sets the window zoom, as ⌘+ and ⌘− do.
                let percent: u32 = arg.parse().context("zoom needs a percentage")?;
                cx.update(|cx| crate::zoom::Zoom::set(percent, cx));
                // The first frame hands the level to the platform layer, which applies it on
                // the next turn of the main loop; the second is laid out at the new level.
                draw_frame(window, cx)?;
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                draw_frame(window, cx)?;
            }
            "frame" => {
                draw_frame(window, cx)?;
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                draw_frame(window, cx)?;
            }
            "shot" => {
                cx.update_window(window, |_, window, _| window.refresh())?;
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                // The Linux platform layer has no offscreen render of a window, so the shot is
                // of the session's display: `grim` on Wayland, `import` on X11.
                #[cfg(target_os = "linux")]
                {
                    draw_frame(window, cx)?;
                    cx.background_executor()
                        .timer(Duration::from_millis(600))
                        .await;
                    system::screenshot(arg, cx).await?;
                    log::info!("captured {arg}");
                }
                // A locked or covered screen gets no display-link frames, so
                // draw one here before reading it back.
                #[cfg(not(target_os = "linux"))]
                {
                    let (mut image, viewport) = cx.update_window(window, |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                        window
                            .render_to_image()
                            .map(|image| (image, window.viewport_size()))
                    })??;
                    paste_page(&mut image, viewport, view, window, cx).await?;
                    image.save(arg).with_context(|| format!("saving {arg}"))?;
                    log::info!("captured {arg}");
                }
            }
            "bwait" => {
                let started = std::time::Instant::now();
                loop {
                    let view = view.clone();
                    // An offscreen window gets no display-link frames: lay it out here, so a
                    // tab that was never shown starts its editor.
                    let frame = cx.update_window(window, move |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                        view.read_with(cx, |this, cx| {
                            this.active_extension_view()
                                .and_then(|v| v.read(cx).first_frame())
                        })
                        .ok()
                        .flatten()
                    })?;
                    if let Some(frame) = frame {
                        log::info!("board first frame {:.1} ms", frame.as_secs_f64() * 1000.0);
                        break;
                    }
                    if started.elapsed() > Duration::from_secs(30) {
                        return Err(anyhow!("no board frame within 30 s"));
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
            }
            "click" | "dclick" | "drag" => {
                let n: Vec<f32> = arg
                    .split(',')
                    .map(|v| v.trim().parse::<f32>())
                    .collect::<Result<_, _>>()
                    .context("coordinates")?;
                let points: Vec<(f32, f32)> = match (verb, n.as_slice()) {
                    ("drag", [x1, y1, x2, y2]) => (0..=10)
                        .map(|i| {
                            let t = i as f32 / 10.0;
                            (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t)
                        })
                        .collect(),
                    (_, [x, y]) => vec![(*x, *y)],
                    _ => return Err(anyhow!("{verb} needs coordinates")),
                };
                let clicks = if verb == "dclick" { 2 } else { 1 };
                for click in 1..=clicks {
                    pointer(view, window, cx, &points, click).await?;
                }
            }
            "key" => {
                // `Keystroke::parse`'s error borrows its input for 'static; capture steps are few, so
                // the step's text is leaked.
                let source: &'static str = Box::leak(arg.to_string().into_boxed_str());
                let keystroke =
                    gpui::Keystroke::parse(source).map_err(|e| anyhow!("bad keystroke: {e}"))?;
                cx.update_window(window, move |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                            keystroke: keystroke.clone(),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                        cx,
                    );
                })?;
            }
            "changed" => {
                // Waits until the active text editor's text changes, at most 3 minutes.
                let read = |cx: &mut AsyncApp| {
                    let view = view.clone();
                    cx.update_window(window, move |_, _, cx| {
                        view.read_with(cx, |this, cx| {
                            this.active_text_editor().map(|e| e.read(cx).text(cx))
                        })
                        .ok()
                        .flatten()
                    })
                };
                let start = read(cx)?;
                for _ in 0..1800 {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if read(cx)? != start {
                        break;
                    }
                }
            }
            "mem" => {
                let view = view.clone();
                let stats = cx.update_window(window, move |_, _, cx| {
                    view.read_with(cx, |this, cx| {
                        this.active_text_editor()
                            .and_then(|e| e.read(cx).blocks_view().cloned())
                            .map(|md| md.read(cx).diagram_cache_stats())
                    })
                    .ok()
                    .flatten()
                })?;
                sample_memory(arg, stats)?;
            }
            "scrollcpu" => {
                let n: Vec<&str> = arg.split(',').map(str::trim).collect();
                let label = n.first().copied().unwrap_or("scroll").to_string();
                let count: usize = n.get(1).and_then(|v| v.parse().ok()).context("count")?;
                let dy: f32 = n.get(2).and_then(|v| v.parse().ok()).context("dy")?;
                let mut times = Vec::with_capacity(count);
                for _ in 0..count {
                    let ms = cx.update_window(window, move |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                position: gpui::point(gpui::px(700.), gpui::px(450.)),
                                delta: gpui::ScrollDelta::Pixels(gpui::point(
                                    gpui::px(0.),
                                    gpui::px(dy),
                                )),
                                modifiers: gpui::Modifiers::default(),
                                touch_phase: gpui::TouchPhase::Moved,
                                source: gpui::ScrollSource::Pointer,
                            }),
                            cx,
                        );
                        let start = std::time::Instant::now();
                        window.refresh();
                        window.draw(cx).clear(cx);
                        start.elapsed().as_secs_f64() * 1000.
                    })?;
                    times.push(ms);
                    // Lets the diagram rasters that frame asked for finish and land.
                    cx.background_executor()
                        .timer(Duration::from_millis(30))
                        .await;
                }
                times.sort_by(|a, b| a.total_cmp(b));
                let pick = |q: f64| {
                    times
                        .get(((times.len() as f64 * q) as usize).min(times.len().saturating_sub(1)))
                        .copied()
                };
                append_mem_line(&serde_json::json!({
                    "label": label, "n": count,
                    "p50_ms": pick(0.5), "p95_ms": pick(0.95), "max_ms": times.last(),
                }))?;
            }
            "keylat" => {
                let n: Vec<&str> = arg.split(',').map(str::trim).collect();
                let label = n.first().copied().unwrap_or("keys").to_string();
                let count: usize = n.get(1).and_then(|v| v.parse().ok()).context("count")?;
                let key = n
                    .get(2)
                    .copied()
                    .filter(|k| !k.is_empty())
                    .unwrap_or("right");
                let every: u64 = n.get(3).and_then(|v| v.parse().ok()).unwrap_or(50);
                let bound: f64 = n.get(4).and_then(|v| v.parse().ok()).unwrap_or(30.);
                let wall = || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64() * 1000.)
                        .unwrap_or(0.)
                };
                let mut over: Vec<[f64; 2]> = Vec::new();
                let source: &'static str = Box::leak(key.to_string().into_boxed_str());
                let keystroke =
                    gpui::Keystroke::parse(source).map_err(|e| anyhow!("bad keystroke: {e}"))?;
                let mut times = Vec::with_capacity(count);
                for _ in 0..count {
                    let view = view.clone();
                    let keystroke = keystroke.clone();
                    let begin_wall = wall();
                    let started = cx.update_window(window, move |_, window, cx| {
                        let begin = std::time::Instant::now();
                        let board = view
                            .read_with(cx, |this, _| this.active_extension_view())
                            .ok()
                            .flatten();
                        if let Some(board) = board {
                            let frames = board.read(cx).frames();
                            window.dispatch_event(
                                gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                                    keystroke: keystroke.clone(),
                                    is_held: false,
                                    prefer_character_input: false,
                                }),
                                cx,
                            );
                            window.dispatch_event(
                                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                                cx,
                            );
                            return (begin, Some((board, frames)));
                        }
                        let markdown = view
                            .read_with(cx, |this, cx| {
                                this.active_text_editor().and_then(|e| {
                                    let e = e.read(cx);
                                    (e.view_mode() == Some(crate::editors::ViewMode::Rendered))
                                        .then(|| e.blocks_view().cloned())
                                        .flatten()
                                })
                            })
                            .ok()
                            .flatten();
                        match markdown {
                            Some(md) => {
                                md.update(cx, |md, cx| md.type_for_capture("x", window, cx))
                            }
                            None => {
                                let _ = view.update(cx, |this, cx| {
                                    if let Some(editor) = this.active_text_editor() {
                                        let state = editor.read(cx).state().clone();
                                        state.update(cx, |state, cx| {
                                            state.insert("x".to_string(), window, cx)
                                        });
                                    }
                                });
                            }
                        }
                        window.refresh();
                        window.draw(cx).clear(cx);
                        (begin, None)
                    })?;
                    let (begin, board) = started;
                    if let Some((board, frames)) = board {
                        // The editor draws in its own process: wait for its next frame.
                        for _ in 0..500 {
                            cx.background_executor()
                                .timer(Duration::from_millis(1))
                                .await;
                            let now = cx.update_window(window, {
                                let board = board.clone();
                                move |_, _, cx| board.read(cx).frames()
                            })?;
                            if now > frames {
                                break;
                            }
                        }
                    }
                    let took = begin.elapsed().as_secs_f64() * 1000.;
                    if took > bound {
                        over.push([begin_wall.round(), wall().round()]);
                    }
                    times.push(took);
                    cx.background_executor()
                        .timer(Duration::from_millis(every))
                        .await;
                }
                times.sort_by(|a, b| a.total_cmp(b));
                let pick = |q: f64| {
                    times
                        .get(((times.len() as f64 * q) as usize).min(times.len().saturating_sub(1)))
                        .copied()
                };
                append_mem_line(&serde_json::json!({
                    "label": label, "n": count,
                    "p50_ms": pick(0.5), "p95_ms": pick(0.95), "max_ms": times.last(),
                    "over": over,
                }))?;
            }
            "mdtype" | "mdcaret" | "mdselect" | "mdcode" | "mdkey" | "mdexpand" | "mdzoom"
            | "mdpan" => {
                let arg = arg.to_string();
                let verb = verb.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let markdown = view
                        .read_with(cx, |this, cx| {
                            this.active_text_editor()
                                .and_then(|e| e.read(cx).blocks_view().cloned())
                        })
                        .ok()
                        .flatten();
                    let Some(markdown) = markdown else { return };
                    markdown.update(cx, |md, cx| match verb.as_str() {
                        "mdtype" => md.type_for_capture(&arg.replace("\\n", "\n"), window, cx),
                        "mdcode" => {
                            // `d<k>` is the kth diagram block, counting from 0.
                            let ix = match arg.strip_prefix('d') {
                                Some(k) => md.nth_diagram_block(k.parse().unwrap_or(0)),
                                None => arg.parse().ok(),
                            };
                            md.toggle_diagram_code(ix.unwrap_or(0), window, cx)
                        }
                        "mdexpand" => md.expand_diagram(arg.parse().unwrap_or(0), window, cx),
                        "mdzoom" | "mdpan" => {
                            if let Some(dialog) = md.diagram_dialog().cloned() {
                                let nums: Vec<f32> = arg
                                    .split(',')
                                    .filter_map(|n| n.trim().parse().ok())
                                    .collect();
                                dialog.update(cx, |d, cx| match (verb.as_str(), &nums[..]) {
                                    ("mdzoom", [percent]) => d.set_zoom(percent / 100., cx),
                                    ("mdpan", [dx, dy]) => d.pan(*dx, *dy, cx),
                                    _ => {}
                                });
                            }
                        }
                        "mdkey" => {
                            if arg == "escape" {
                                window.dispatch_action(
                                    Box::new(crate::editors::blocks::view::Escape),
                                    cx,
                                );
                            }
                        }
                        _ => {
                            let (a, b) = arg.split_once("..").unwrap_or((&arg, &arg));
                            let a = a.trim().parse().unwrap_or(0);
                            let b = b.trim().parse().unwrap_or(a);
                            md.select_source(a, b, window, cx);
                        }
                    });
                })?;
            }
            "mark" | "commit" => {
                let text = arg.to_string();
                let marking = verb == "mark";
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let board = view
                        .read_with(cx, |this, _| this.active_extension_view())
                        .ok()
                        .flatten();
                    if let Some(board) = board {
                        board.update(cx, |board, cx| {
                            use gpui::EntityInputHandler as _;
                            if marking {
                                let len = text.encode_utf16().count();
                                board.replace_and_mark_text_in_range(
                                    None,
                                    &text,
                                    Some(len..len),
                                    window,
                                    cx,
                                );
                            } else {
                                board.replace_text_in_range(None, &text, window, cx);
                            }
                        });
                    }
                })?;
            }
            "surface" => {
                let path = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    view.read_with(cx, |this, cx| match this.active_extension_view() {
                        Some(board) => board.read(cx).write_png(std::path::Path::new(&path)),
                        None => Err(anyhow!("the active tab has no extension editor")),
                    })
                })???;
                log::info!("wrote the surface to {arg}");
            }
            "drop" => {
                // `x,y,path`: a file from Finder let go at window point x, y. Several files are
                // separated by `|`.
                let mut parts = arg.splitn(3, ',');
                let (Some(x), Some(y), Some(path)) = (parts.next(), parts.next(), parts.next())
                else {
                    return Err(anyhow!("drop needs x,y,path"));
                };
                let position = gpui::point(gpui::px(x.parse()?), gpui::px(y.parse()?));
                let paths =
                    gpui::ExternalPaths(path.split('|').map(std::path::PathBuf::from).collect());
                cx.update_window(window, move |_, window, cx| {
                    for event in [
                        gpui::FileDropEvent::Entered { position, paths },
                        gpui::FileDropEvent::Pending { position },
                        gpui::FileDropEvent::Submit { position },
                    ] {
                        window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
                    }
                })?;
            }
            "panelanswer" => {
                let paths: Vec<std::path::PathBuf> = arg
                    .split('|')
                    .filter(|p| !p.is_empty())
                    .map(std::path::PathBuf::from)
                    .collect();
                cx.update(|cx| {
                    if paths.is_empty() {
                        crate::extensions::panels::clear_panels(cx);
                    } else {
                        crate::extensions::panels::set_panels(
                            std::rc::Rc::new(AnswerPanels(paths)),
                            cx,
                        );
                    }
                });
            }
            "sheetok" | "sheetcancel" | "nsclick" | "nsdrag" => {
                system::native_step(verb, arg, window, cx).await?;
            }
            "move" => {
                // `x,y`: the pointer moves to window point x, y, for hover states and tooltips.
                let (x, y) = arg
                    .split_once(',')
                    .ok_or_else(|| anyhow!("move needs x,y"))?;
                let position = gpui::point(gpui::px(x.parse()?), gpui::px(y.parse()?));
                cx.update_window(window, move |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position,
                            pressed_button: None,
                            modifiers: gpui::Modifiers::default(),
                        }),
                        cx,
                    );
                })?;
            }
            "rclick" => {
                // `x,y`: a right click at window point x, y, for context menus.
                let (x, y) = arg
                    .split_once(',')
                    .ok_or_else(|| anyhow!("rclick needs x,y"))?;
                let position = gpui::point(gpui::px(x.parse()?), gpui::px(y.parse()?));
                cx.update_window(window, move |_, window, cx| {
                    let button = gpui::MouseButton::Right;
                    let modifiers = gpui::Modifiers::default();
                    window.dispatch_event(
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button,
                            position,
                            modifiers,
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button,
                            position,
                            modifiers,
                            click_count: 1,
                        }),
                        cx,
                    );
                })?;
            }
            "moremenu" => {
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    view.update(cx, |this, cx| this.open_more_submenu(cx))
                })??;
            }
            "install" => {
                let id = arg.to_string();
                cx.update(|cx| drop(crate::extensions::ExtensionHost::install(&id, cx)));
            }
            "iwait" => {
                let started = std::time::Instant::now();
                while cx.update(|cx| {
                    let catalog = crate::extensions::ExtensionHost::catalog(cx);
                    catalog.is_some_and(|c| {
                        c.extensions.iter().any(|e| {
                            crate::extensions::ExtensionHost::install_status(&e.id, cx)
                                == Some(crate::extensions::InstallStatus::Installing)
                        })
                    })
                }) && started.elapsed() < Duration::from_secs(120)
                {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
                log::info!("installs done after {} ms", started.elapsed().as_millis());
            }
            "remove" => {
                let id = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| this.remove_extension(&id, window, cx))
                })??;
            }
            "codemenu" => {
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    view.update(cx, |this, cx| this.open_code_submenu(cx))
                })??;
            }
            "create" => {
                // Chooses the "+" menu's type `label`, which opens an untitled tab of it.
                let label = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let kind = crate::workspace::new_file_types(cx)
                        .into_iter()
                        .find(|k| k.label == label)
                        .ok_or_else(|| anyhow!("the + menu has no {label}"))?;
                    view.update(cx, |this, cx| this.choose_new_file_type(kind, window, cx))?;
                    anyhow::Ok(())
                })??;
            }
            "saveto" | "saveto-cancel" => {
                // The first save of the active untitled tab, as if the Save panel answered
                // `path`, or Cancel. The native panel itself can't be driven from here.
                let path = (verb == "saveto").then(|| std::path::PathBuf::from(arg));
                let view = view.clone();
                let task = cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.save_active_untitled_to(path, window, cx)
                    })
                })??;
                task.await?;
            }
            "preview" => {
                // The active tab's media view: what it shows, the player and the zoom.
                let path = arg.to_string();
                let view = view.clone();
                let json = cx.update_window(window, move |_, _, cx| {
                    let preview = view
                        .read_with(cx, |this, _| {
                            this.active_index().and_then(|ix| this.preview_at(ix))
                        })
                        .ok()
                        .flatten()
                        .context("the active tab has no preview")?;
                    let p = preview.read(cx);
                    let zoom = p.zoom().map(|z| {
                        let (x, y, w, h) = z.layout();
                        serde_json::json!({
                            "fit": z.is_fit(), "scale": z.scale(), "canPan": z.can_pan(),
                            "x": x, "y": y, "width": w, "height": h,
                            "stage": [z.stage.0, z.stage.1],
                        })
                    });
                    anyhow::Ok(serde_json::json!({
                        "kind": p.kind().label(),
                        "status": format!("{:?}", p.status()),
                        "pixelSize": p.pixel_size(),
                        "playing": p.is_playing(),
                        "muted": p.is_muted(),
                        "position": p.position(),
                        "duration": p.duration(),
                        "hasFrame": p.has_frame(),
                        "frames": p.frame_count(),
                        "zoom": zoom,
                    }))
                })??;
                std::fs::write(&path, serde_json::to_vec_pretty(&json)?)?;
            }
            "seek" => {
                let seconds: f64 = arg.parse().context("seek needs seconds")?;
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let preview = view
                        .read_with(cx, |this, _| {
                            this.active_index().and_then(|ix| this.preview_at(ix))
                        })
                        .ok()
                        .flatten();
                    if let Some(preview) = preview {
                        preview.update(cx, |p, cx| p.seek(seconds, cx));
                    }
                })?;
            }
            "play" | "mute" => {
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let preview = view
                        .read_with(cx, |this, _| {
                            this.active_index().and_then(|ix| this.preview_at(ix))
                        })
                        .ok()
                        .flatten();
                    if let Some(preview) = preview {
                        preview.update(cx, |p, cx| {
                            if verb == "play" {
                                p.toggle_playback(cx)
                            } else {
                                p.toggle_mute(cx)
                            }
                        });
                    }
                })?;
            }
            "vframe" => {
                // The video frame on screen, as a PNG.
                let path = arg.to_string();
                let view = view.clone();
                cx.update_window(window, move |_, _, cx| {
                    let frame = view
                        .read_with(cx, |this, cx| {
                            let ix = this.active_index()?;
                            this.preview_at(ix)?.read(cx).frame()
                        })
                        .ok()
                        .flatten()
                        .context("no video frame on screen")?;
                    let (width, height, rgba) = crate::preview::av::frame_rgba(&frame)
                        .context("the frame cannot be read")?;
                    crate::extensions::view::write_png(
                        std::path::Path::new(&path),
                        width,
                        height,
                        &rgba,
                    )
                })??;
            }
            "scroll" | "pinch" => {
                // `scroll:x,y,dx,dy[,cmd]` and `pinch:x,y,delta`, at window point x, y.
                let n: Vec<&str> = arg.split(',').map(str::trim).collect();
                let num = |i: usize| -> Result<f32> {
                    n.get(i)
                        .context("missing number")?
                        .parse::<f32>()
                        .context("bad number")
                };
                let position = gpui::point(gpui::px(num(0)?), gpui::px(num(1)?));
                let event = if verb == "scroll" {
                    let modifiers = gpui::Modifiers {
                        platform: n.get(4) == Some(&"cmd"),
                        ..Default::default()
                    };
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(num(2)?),
                            gpui::px(num(3)?),
                        )),
                        modifiers,
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    })
                } else {
                    gpui::PlatformInput::Pinch(gpui::PinchEvent {
                        position,
                        delta: num(2)?,
                        modifiers: gpui::Modifiers::default(),
                        phase: gpui::TouchPhase::Moved,
                    })
                };
                cx.update_window(window, move |_, window, cx| {
                    window.dispatch_event(event, cx);
                })?;
            }
            "open" => {
                let path = std::path::PathBuf::from(arg);
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    view.update(cx, |this, cx| this.open_path(&path, window, cx))
                })???;
            }
            "kill" | "restart" => {
                let restart = verb == "restart";
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let board = view
                        .read_with(cx, |this, _| this.active_extension_view())
                        .ok()
                        .flatten();
                    if let Some(board) = board {
                        board.update(cx, |board, cx| {
                            if restart {
                                board.restart(window, cx);
                            } else {
                                board.kill_process();
                            }
                        });
                    }
                })?;
            }
            "menus" => {
                // The menu bar as Margin sets it, and which items the focused view enables.
                let path = arg.to_string();
                let view = view.clone();
                let json = cx.update_window(window, move |_, window, cx| {
                    // Availability follows the last drawn frame's focus path.
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let state = view.read_with(cx, |this, cx| this.menu_state(window, cx))?;
                    let menus = crate::menus::app_menus(&state);
                    let mut enabled = serde_json::Map::new();
                    for (name, action) in crate::menus::menu_actions(&menus) {
                        enabled
                            .insert(name, window.is_action_available(action.as_ref(), cx).into());
                    }
                    anyhow::Ok(serde_json::json!({
                        "menus": crate::menus::describe(&menus),
                        "enabled": enabled,
                    }))
                })??;
                std::fs::write(&path, serde_json::to_vec_pretty(&json)?)?;
            }
            "state" => {
                let path = arg.to_string();
                let view = view.clone();
                let state = cx.update_window(window, move |_, window, cx| {
                    let mut state = view.read_with(cx, state_json)?;
                    let bounds = window.bounds();
                    state["window"] = serde_json::json!({
                        "fullscreen": window.is_fullscreen(),
                        "x": bounds.origin.x.as_f32(),
                        "y": bounds.origin.y.as_f32(),
                        "width": bounds.size.width.as_f32(),
                        "height": bounds.size.height.as_f32(),
                        "zoomPercent": crate::zoom::Zoom::percent(cx),
                        // What the platform layer applies to this window: 1 while presenting.
                        // SAFETY: the window's own live content view, on the main thread.
                        "windowZoom": system::window_zoom(window),
                        "scaleFactor": window.scale_factor(),
                        "viewport": [
                            window.viewport_size().width.as_f32(),
                            window.viewport_size().height.as_f32(),
                        ],
                    });
                    anyhow::Ok(state)
                })??;
                std::fs::write(&path, serde_json::to_vec_pretty(&state)?)?;
                log::info!("wrote state to {path}");
            }
            "quit" => {
                cx.update(|cx| cx.quit());
            }
            "slash" => {
                // Types `/<query>` into the composer, which opens the `/` menu.
                let text = format!("/{arg}");
                let view = view.clone();
                cx.update_window(window, move |_, window, cx| {
                    let chat = view
                        .read_with(cx, |this, _| this.active_chat())
                        .ok()
                        .flatten();
                    if let Some(chat) = chat {
                        chat.update(cx, |chat, cx| {
                            chat.set_draft(&text, window, cx);
                            chat.focus_composer(window, cx);
                        });
                    }
                })?;
            }
            other => return Err(anyhow!("unknown capture step {other}")),
        }
    }
    Ok(())
}

/// Appends one memory sample to `MARGIN_MEM_OUT` and saves `footprint` and `vmmap` output next
/// to it, for the `mem:<label>` step.
fn sample_memory(label: &str, cache: Option<(usize, usize)>) -> Result<()> {
    use std::process::Command;
    let out = std::env::var_os("MARGIN_MEM_OUT").context("mem needs MARGIN_MEM_OUT")?;
    let out = std::path::PathBuf::from(out);
    let dir = std::path::PathBuf::from(format!("{}.d", out.display()));
    std::fs::create_dir_all(&dir)?;
    let pid = std::process::id().to_string();
    let name: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let json = dir.join(format!("{name}.footprint.json"));
    let footprint = Command::new("footprint")
        .args(["-p", &pid, "-f", "bytes", "-j"])
        .arg(&json)
        .output()?;
    std::fs::write(dir.join(format!("{name}.footprint.txt")), &footprint.stdout)?;
    let vmmap = Command::new("vmmap").args(["--summary", &pid]).output()?;
    std::fs::write(dir.join(format!("{name}.vmmap.txt")), &vmmap.stdout)?;
    let phys = std::fs::read(&json)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["processes"][0]["auxiliary"]["phys_footprint"].as_u64());
    let rss = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map(|kb| kb * 1024);
    let line = serde_json::json!({
        "label": label,
        "phys_footprint": phys,
        "rss": rss,
        "cache_bytes": cache.map(|c| c.0),
        "cache_entries": cache.map(|c| c.1),
    });
    append_mem_line(&line)
}

/// Appends one JSON line to the file in `MARGIN_MEM_OUT`.
fn append_mem_line(line: &serde_json::Value) -> Result<()> {
    use std::io::Write as _;
    let out = std::env::var_os("MARGIN_MEM_OUT").context("needs MARGIN_MEM_OUT")?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)?;
    writeln!(file, "{line}")?;
    Ok(())
}

/// Draws the frame a window on screen would draw next. An offscreen window gets no display-link
/// frames, and the window applies a new zoom level as it renders.
fn draw_frame(window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
}

/// Answers every file panel with the same paths, for `panelanswer`.
struct AnswerPanels(Vec<std::path::PathBuf>);

impl crate::extensions::panels::FilePanels for AnswerPanels {
    fn show(
        &self,
        request: crate::extensions::panels::PanelRequest,
        _: &mut gpui::Window,
        _: &mut gpui::App,
    ) -> futures::channel::oneshot::Receiver<Option<Vec<std::path::PathBuf>>> {
        log::info!("capture answers the panel {request:?} with {:?}", self.0);
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Some(self.0.clone()));
        rx
    }
}

/// Moves to the points in turn with the button down from the first to the last: a click for one
/// point, a drag for several.
async fn pointer(
    view: &WeakEntity<MarginWindow>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    points: &[(f32, f32)],
    click_count: usize,
) -> Result<()> {
    use gpui::{Modifiers, MouseButton, PlatformInput, point, px};
    let view = view.clone();
    let origin = cx.update_window(window, move |_, _, cx| {
        view.read_with(cx, |this, cx| {
            this.active_extension_view().map(|b| b.read(cx).origin())
        })
        .ok()
        .flatten()
    })?;
    // Without an extension editor the points are window points.
    let origin = origin.unwrap_or_default();
    let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
    let (first, last) = match (points.first(), points.last()) {
        (Some(f), Some(l)) => (*f, *l),
        _ => return Ok(()),
    };
    let send = |event: PlatformInput, cx: &mut AsyncApp| {
        cx.update_window(window, move |_, window, cx| {
            window.dispatch_event(event, cx);
        })
    };
    send(
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: at(first),
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    )?;
    cx.background_executor()
        .timer(Duration::from_millis(40))
        .await;
    send(
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: at(first),
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        }),
        cx,
    )?;
    for p in points.iter().skip(1) {
        cx.background_executor()
            .timer(Duration::from_millis(30))
            .await;
        send(
            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at(*p),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }),
            cx,
        )?;
    }
    cx.background_executor()
        .timer(Duration::from_millis(40))
        .await;
    send(
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: at(last),
            modifiers: Modifiers::default(),
            click_count,
        }),
        cx,
    )?;
    cx.background_executor()
        .timer(Duration::from_millis(60))
        .await;
    Ok(())
}

/// The window's tabs as JSON, for evidence.
fn state_json(this: &MarginWindow, cx: &App) -> serde_json::Value {
    let mut tabs = Vec::new();
    let mut ix = 0;
    while let Some(chat) = this.chat_at(ix) {
        let chat = chat.read(cx);
        let board = this.extension_view_at(ix).map(|b| {
            let b = b.read(cx);
            serde_json::json!({
                "doc": b.doc_id(),
                "pid": b.pid(),
                "status": format!("{:?}", b.status()),
                "dirty": b.is_dirty(),
                "frames": b.frames(),
                "firstFrameMs": b.first_frame().map(|d| d.as_secs_f64() * 1000.0),
                "selection": b.selection(),
                "presenting": b.presenting(),
            })
        });
        // Every write to the file should have a step: a break is a version history skipped.
        let breaks = this.tab_path(ix).and_then(|path| {
            let hub = crate::agents::AgentHub::global(cx)?;
            let history = margin_agent::history::History::open(
                hub.data(),
                &margin_agent::policy::canonical(&path),
            )
            .ok()?;
            // A file the editor opens by path (a video) is not read.
            let by_path = this
                .extension_view_at(ix)
                .is_some_and(|view| view.read(cx).editor().opens_by_path(&path));
            let disk = if by_path {
                None
            } else {
                std::fs::read(&path).ok()
            };
            Some(history.breaks(disk.as_deref()))
        });
        tabs.push(serde_json::json!({
            "path": this.tab_path(ix),
            "editor": this.tab_editor_kind(ix, cx),
            "historyBreaks": breaks,
            "dirty": this.tab_dirty(ix, cx),
            "recoveredNote": this.tab_recovered_note(ix, cx),
            "untitled": this.tab_untitled(ix),
            "chip": chat.selection_chip().map(|c| c.label.clone()),
            "items": chat.items().iter().map(|i| format!("{i:?}").chars().take(300).collect::<String>()).collect::<Vec<_>>(),
            "board": board,
        }));
        ix += 1;
    }
    serde_json::json!({
        "active": this.active_index(),
        "newFileMenu": this.new_file_menu_open(),
        "newFileTypes": crate::workspace::new_file_types(cx)
            .iter()
            .map(|k| format!("{} .{}", k.label, k.extension))
            .collect::<Vec<_>>(),
        "tabs": tabs,
        "installed": crate::extensions::ExtensionHost::installed(cx)
            .iter()
            .map(|e| format!("{} {} at {}", e.id, e.version, e.folder.display()))
            .collect::<Vec<_>>(),
        "env": {
            "PATH": std::env::var("PATH").unwrap_or_default(),
        },
        "agents": crate::agents::AgentHub::global(cx).map(|hub| hub
            .detected()
            .iter()
            .map(|a| format!("{}: {}", a.spec.id, a.launch.as_ref().map_or("not found".to_string(), |l| format!("{l:?}").chars().take(160).collect())))
            .collect::<Vec<_>>()),
    })
}

/// The active tab's rendered page, while it shows.
fn active_page(
    view: &WeakEntity<MarginWindow>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<Option<gpui::Entity<crate::webext::WebExtView>>> {
    let view = view.clone();
    cx.update_window(window, move |_, _, cx| {
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .ok()
            .flatten()?;
        let editor = editor.read(cx);
        editor
            .is_rendered()
            .then(|| editor.page().cloned())
            .flatten()
    })
}

/// Pastes WebKit's snapshot of the active rendered page under GPUI's frame, where the page is.
#[cfg(not(target_os = "linux"))]
async fn paste_page(
    image: &mut image::RgbaImage,
    viewport: gpui::Size<gpui::Pixels>,
    view: &WeakEntity<MarginWindow>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<()> {
    let Some(html) = active_page(view, window, cx)? else {
        return Ok(());
    };
    let (bounds, shot) =
        cx.update(|cx| html.update(cx, |html, cx| (html.bounds(), html.snapshot(cx))));
    let (Some(bounds), Some(shot)) = (bounds, shot) else {
        return Ok(());
    };
    let png = shot.await.context("the page went away")??;
    let page = image::load_from_memory(&png)?.to_rgba8();
    let scale = image.width() as f32 / viewport.width.as_f32();
    let x = (bounds.origin.x.as_f32() * scale).round() as u32;
    let y = (bounds.origin.y.as_f32() * scale).round() as u32;
    let w = (bounds.size.width.as_f32() * scale).round() as u32;
    let h = (bounds.size.height.as_f32() * scale).round() as u32;
    let page = image::imageops::resize(
        &page,
        w.max(1),
        h.max(1),
        image::imageops::FilterType::Triangle,
    );
    // GPUI's pixels go over the page, as on screen: a popover covers it, the hole shows it.
    for (px, py, below) in page.enumerate_pixels() {
        let (ix, iy) = (x + px, y + py);
        if ix >= image.width() || iy >= image.height() {
            continue;
        }
        let above = *image.get_pixel(ix, iy);
        let a = f32::from(above[3]) / 255.;
        let mix =
            |c: usize| (f32::from(above[c]) * a + f32::from(below[c]) * (1. - a)).round() as u8;
        image.put_pixel(ix, iy, image::Rgba([mix(0), mix(1), mix(2), 255]));
    }
    Ok(())
}

/// One `pi:` step ([the module docs](self) list them).
fn pi_step(
    arg: &str,
    view: &WeakEntity<MarginWindow>,
    window: &mut gpui::Window,
    cx: &mut App,
) -> Result<()> {
    use crate::pi_dialog::{Origin, Provider};
    use crate::pi_setup::{KeyFormat, PiSetup, PiState};
    let (verb, value) = arg.split_once('=').unwrap_or((arg, ""));
    let dialog = view
        .read_with(cx, |this, _| this.pi_dialog())
        .ok()
        .flatten();
    match verb {
        "open" => view.update(cx, |this, cx| {
            let origin = if this.settings_dialog().is_some() {
                Origin::Settings
            } else {
                Origin::Chat
            };
            this.open_pi_setup(origin, window, cx)
        })?,
        "close" => view.update(cx, |this, cx| this.close_pi_setup(window, cx))?,
        "state" => {
            let setup = PiSetup::global(cx).context("Pi setup is off")?;
            let mut parts = value.splitn(3, ',');
            let kind = parts.next().unwrap_or_default();
            let first = parts.next().unwrap_or_default().to_string();
            let second = parts.next().unwrap_or_default().to_string();
            let number = |text: &str| text.parse::<u64>().context("bad number");
            let state = match kind {
                "notinstalled" => PiState::NotInstalled,
                "installing" => PiState::Installing {
                    done: number(&first)?,
                    total: number(&second)?,
                },
                "failed" => PiState::InstallFailed {
                    reason: format!("{first}{}", if second.is_empty() { "" } else { "," })
                        + &second,
                },
                "installed" => PiState::Installed,
                "signingin" => PiState::SigningIn {
                    url: Some(first).filter(|url| !url.is_empty()),
                },
                "notaccepted" => PiState::KeyNotAccepted {
                    message: format!("{first}{}", if second.is_empty() { "" } else { "," })
                        + &second,
                },
                "ready" => PiState::Ready,
                other => return Err(anyhow!("unknown Pi state {other}")),
            };
            setup.update(cx, |setup, cx| setup.force_state(state, cx));
        }
        _ => {
            let dialog = dialog.context("the Set up Pi dialog is not open")?;
            match verb {
                "key" => dialog.update(cx, |d, cx| d.choose_key(window, cx)),
                "provider" => {
                    let provider = match value {
                        "anthropic" => Provider::Anthropic,
                        "custom" => Provider::Custom,
                        "openai" => Provider::OpenAi,
                        other => return Err(anyhow!("unknown Pi provider {other}")),
                    };
                    dialog.update(cx, |d, cx| d.set_provider(provider, cx));
                }
                "format" => {
                    let format = match value {
                        "anthropic" => KeyFormat::Anthropic,
                        "openai" => KeyFormat::OpenAi,
                        other => return Err(anyhow!("unknown Pi key format {other}")),
                    };
                    dialog.update(cx, |d, cx| d.set_format(format, cx));
                }
                "fill" => {
                    let mut parts = value.splitn(3, '|');
                    let endpoint = parts.next().unwrap_or_default();
                    let model = parts.next().unwrap_or_default();
                    let key = parts.next().unwrap_or_default();
                    dialog.update(cx, |d, cx| d.fill(endpoint, model, key, window, cx));
                }
                other => return Err(anyhow!("unknown Pi step {other}")),
            }
        }
    }
    Ok(())
}
