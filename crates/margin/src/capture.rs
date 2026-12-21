//! Offscreen screenshots for evidence, built only with the `capture` feature.
//!
//! `MARGIN_CAPTURE` holds steps separated by `;`:
//!
//! - `wait:<ms>` waits.
//! - `type:<text>` types into the active editor at the caret (`\n` is a newline).
//! - `action:<save|close|new|tab1|tab2|tab3>` runs a command.
//! - `write:<path>=<text>` writes a file on disk, as another program would.
//! - `prompt:<text>` sends a prompt in the active tab's chat.
//! - `idle` waits until the active chat's turn ends (at most 3 minutes).
//! - `select:<start>..<end>` selects a byte range in the active editor.
//! - `picker` and `history` open the agent picker and the history popover.
//! - `undo` undoes the active chat's last agent turn, like the Edited card.
//! - `shot:<png>` renders the window offscreen to a PNG.
//! - `quit` quits.
//!
//! Rendering goes through `Window::render_to_image`, so it works while the
//! screen is locked or the window is covered.

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, WeakEntity};

use crate::workspace::{
    ActivateTab1, ActivateTab2, ActivateTab3, CloseTab, MarginWindow, NewMarkdownFile, Save,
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
                    "new" => Box::new(NewMarkdownFile),
                    "tab1" => Box::new(ActivateTab1),
                    "tab2" => Box::new(ActivateTab2),
                    "tab3" => Box::new(ActivateTab3),
                    other => return Err(anyhow!("unknown action {other}")),
                };
                cx.update_window(window, move |_, window, cx| {
                    window.dispatch_action(action, cx)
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
            "write" => {
                let (path, text) = arg.split_once('=').context("write needs <path>=<text>")?;
                std::fs::write(path, text.replace("\\n", "\n"))?;
            }
            "shot" => {
                cx.update_window(window, |_, window, _| window.refresh())?;
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                // A locked or covered screen gets no display-link frames, so
                // draw one here before reading it back.
                let image = cx.update_window(window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    window.render_to_image()
                })??;
                image.save(arg).with_context(|| format!("saving {arg}"))?;
                log::info!("captured {arg}");
            }
            "quit" => {
                cx.update(|cx| cx.quit());
            }
            other => return Err(anyhow!("unknown capture step {other}")),
        }
    }
    Ok(())
}
