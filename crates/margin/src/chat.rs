//! The chat margin. Each tab owns one `ChatPanel`; T3b fills it with the
//! file's chat. For now it is an empty panel with a one-line placeholder.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};

use crate::theme;

pub struct ChatPanel {
    file_name: SharedString,
}

impl ChatPanel {
    pub fn new(file_name: impl Into<SharedString>) -> Self {
        Self {
            file_name: file_name.into(),
        }
    }

    pub fn set_file_name(&mut self, file_name: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.file_name = file_name.into();
        cx.notify();
    }

    pub fn file_name(&self) -> &SharedString {
        &self.file_name
    }
}

impl Render for ChatPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        div()
            .size_full()
            .bg(t.bg_editor)
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .text_size(px(12.))
            .text_color(t.text_3)
            .child(format!("The chat for {} will appear here.", self.file_name))
    }
}
