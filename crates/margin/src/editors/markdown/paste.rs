//! What Paste puts into a Markdown document: Markdown as it is, and rich text from other apps
//! (a browser, Pages, Mail) converted to Markdown.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::App;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// The clipboard as Markdown. Rich text with formatting becomes Markdown; anything else is
/// pasted as its plain text. `plain` asks for the plain text only (Paste and Match Style).
pub fn clipboard_markdown(plain: bool, cx: &App) -> Option<String> {
    if !plain && let Some(html) = clipboard_html() {
        let markdown = html_to_markdown(&html);
        if !markdown.trim().is_empty() {
            return Some(markdown);
        }
    }
    cx.read_from_clipboard()?.text()
}

/// The HTML flavour on the general pasteboard, when it carries formatting worth keeping. Code
/// editors put styled spans there too; those paste as their plain text. Tests use GPUI's own
/// clipboard, so they never read the person's pasteboard.
#[cfg(all(target_os = "macos", not(test)))]
fn clipboard_html() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML};
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeHTML is a constant AppKit string.
    let html = pasteboard.stringForType(unsafe { NSPasteboardTypeHTML })?;
    let html = html.to_string();
    has_formatting(&html).then_some(html)
}

#[cfg(any(not(target_os = "macos"), test))]
fn clipboard_html() -> Option<String> {
    None
}

/// Whether `html` has tags that mean something in Markdown.
fn has_formatting(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "<b>",
        "<b ",
        "<strong",
        "<i>",
        "<i ",
        "<em",
        "<h1",
        "<h2",
        "<h3",
        "<h4",
        "<h5",
        "<h6",
        "<ul",
        "<ol",
        "<li",
        "<a ",
        "<table",
        "<blockquote",
        "<code",
        "<s>",
        "<del",
        "<img",
        "font-weight:bold",
        "font-weight: bold",
        "font-weight:700",
        "font-weight: 700",
    ]
    .iter()
    .any(|tag| lower.contains(tag))
}

/// Converts an HTML fragment to Markdown.
pub fn html_to_markdown(html: &str) -> String {
    let dom = html5ever::parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes());
    let dom = match dom {
        Ok(dom) => dom,
        Err(_) => return String::new(),
    };
    let mut out = Writer::default();
    out.node(&dom.document, &Ctx::default());
    out.finish()
}

#[derive(Clone, Default)]
struct Ctx {
    bold: bool,
    italic: bool,
    strike: bool,
    pre: bool,
    /// List nesting: ordered or not, per level.
    lists: Vec<bool>,
    quote: usize,
}

#[derive(Default)]
struct Writer {
    blocks: Vec<String>,
    line: String,
}

impl Writer {
    /// Ends the current block.
    fn flush(&mut self, ctx: &Ctx) {
        let text = self.line.trim().to_string();
        self.line.clear();
        if text.is_empty() {
            return;
        }
        let quote = "> ".repeat(ctx.quote);
        let text = text
            .lines()
            .map(|l| format!("{quote}{}", l.trim_end()))
            .collect::<Vec<_>>()
            .join("\n");
        self.blocks.push(text);
    }

    fn push_text(&mut self, text: &str, ctx: &Ctx) {
        if ctx.pre {
            self.line.push_str(text);
            return;
        }
        // Collapse white space as a browser does.
        let mut collapsed = String::new();
        let mut space = self.line.ends_with(' ') || self.line.is_empty();
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !space {
                    collapsed.push(' ');
                    space = true;
                }
            } else {
                collapsed.push(ch);
                space = false;
            }
        }
        self.line.push_str(&collapsed);
    }

    fn inline_text(&mut self, handle: &Handle, ctx: &Ctx) -> String {
        let mut inner = Writer::default();
        for child in handle.children.borrow().iter() {
            inner.node(child, ctx);
        }
        let mut text = inner.blocks.join(" ");
        if !inner.line.is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&inner.line);
        }
        text
    }

    /// Wraps the inline content of `handle` in `open` and `close`, keeping spaces outside.
    fn wrap(&mut self, handle: &Handle, ctx: &Ctx, open: &str, close: &str) {
        let text = self.inline_text(handle, ctx);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.push_text(&text, ctx);
            return;
        }
        if text.starts_with(' ') && !self.line.ends_with(' ') {
            self.line.push(' ');
        }
        self.line.push_str(open);
        self.line.push_str(trimmed);
        self.line.push_str(close);
        if text.ends_with(' ') {
            self.line.push(' ');
        }
    }

    fn node(&mut self, handle: &Handle, ctx: &Ctx) {
        match &handle.data {
            NodeData::Document => self.children(handle, ctx),
            NodeData::Text { contents } => {
                let text = contents.borrow().to_string();
                self.push_text(&text, ctx);
            }
            NodeData::Element { name, attrs, .. } => {
                let tag = name.local.to_string();
                let attr = |key: &str| {
                    attrs
                        .borrow()
                        .iter()
                        .find(|a| a.name.local.as_ref() == key)
                        .map(|a| a.value.to_string())
                };
                let style = attr("style").unwrap_or_default().replace(' ', "");
                match tag.as_str() {
                    "head" | "script" | "style" | "meta" | "title" => {}
                    "p" | "div" | "section" | "article" | "header" | "footer" | "main" => {
                        self.flush(ctx);
                        self.children(handle, ctx);
                        self.flush(ctx);
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        self.flush(ctx);
                        let level = tag[1..].parse::<usize>().unwrap_or(1);
                        let text = self.inline_text(handle, ctx);
                        self.line = format!("{} {}", "#".repeat(level), text.trim());
                        self.flush(ctx);
                    }
                    "br" => self.line.push('\n'),
                    "hr" => {
                        self.flush(ctx);
                        self.line = "---".into();
                        self.flush(ctx);
                    }
                    "ul" | "ol" => {
                        self.flush(ctx);
                        let mut inner = ctx.clone();
                        inner.lists.push(tag == "ol");
                        let mut items = Vec::new();
                        let mut number = 1;
                        for child in handle.children.borrow().iter() {
                            if let NodeData::Element { name, .. } = &child.data
                                && name.local.as_ref() == "li"
                            {
                                items.push(self.list_item(child, &inner, number));
                                number += 1;
                            }
                        }
                        let list = items.join("\n");
                        if !list.trim().is_empty() {
                            if ctx.lists.is_empty() {
                                let quote = "> ".repeat(ctx.quote);
                                self.blocks.push(
                                    list.lines()
                                        .map(|l| format!("{quote}{l}"))
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                );
                            } else {
                                self.line.push('\n');
                                self.line.push_str(&list);
                            }
                        }
                    }
                    "blockquote" => {
                        self.flush(ctx);
                        let mut inner = ctx.clone();
                        inner.quote += 1;
                        self.children(handle, &inner);
                        self.flush(&inner);
                    }
                    "pre" => {
                        self.flush(ctx);
                        let mut inner = ctx.clone();
                        inner.pre = true;
                        let text = self.inline_text(handle, &inner);
                        self.blocks
                            .push(format!("```\n{}\n```", text.trim_end_matches('\n')));
                    }
                    "table" => {
                        self.flush(ctx);
                        self.table(handle, ctx);
                    }
                    "b" | "strong" if !ctx.bold => {
                        let mut inner = ctx.clone();
                        inner.bold = true;
                        self.wrap(handle, &inner, "**", "**");
                    }
                    "i" | "em" if !ctx.italic => {
                        let mut inner = ctx.clone();
                        inner.italic = true;
                        self.wrap(handle, &inner, "*", "*");
                    }
                    "s" | "del" | "strike" if !ctx.strike => {
                        let mut inner = ctx.clone();
                        inner.strike = true;
                        self.wrap(handle, &inner, "~~", "~~");
                    }
                    "code" if !ctx.pre => {
                        let text = self.inline_text(handle, ctx);
                        self.line.push('`');
                        self.line.push_str(text.trim());
                        self.line.push('`');
                    }
                    "a" => {
                        let text = self.inline_text(handle, ctx);
                        match attr("href").filter(|h| !h.is_empty()) {
                            Some(href) => self.line.push_str(&format!("[{}]({href})", text.trim())),
                            None => self.push_text(&text, ctx),
                        }
                    }
                    "img" => {
                        let alt = attr("alt").unwrap_or_default();
                        if let Some(src) = attr("src") {
                            self.line.push_str(&format!("![{alt}]({src})"));
                        }
                    }
                    "span" | "font" => {
                        let bold = !ctx.bold
                            && (style.contains("font-weight:bold")
                                || style.contains("font-weight:700")
                                || style.contains("font-weight:600"));
                        let italic = !ctx.italic && style.contains("font-style:italic");
                        let mut inner = ctx.clone();
                        inner.bold |= bold;
                        inner.italic |= italic;
                        match (bold, italic) {
                            (true, true) => self.wrap(handle, &inner, "***", "***"),
                            (true, false) => self.wrap(handle, &inner, "**", "**"),
                            (false, true) => self.wrap(handle, &inner, "*", "*"),
                            (false, false) => self.children(handle, ctx),
                        }
                    }
                    _ => self.children(handle, ctx),
                }
            }
            _ => {}
        }
    }

    fn children(&mut self, handle: &Handle, ctx: &Ctx) {
        for child in handle.children.borrow().iter() {
            self.node(child, ctx);
        }
    }

    fn list_item(&mut self, handle: &Handle, ctx: &Ctx, number: usize) -> String {
        let depth = ctx.lists.len().saturating_sub(1);
        let ordered = ctx.lists.last().copied().unwrap_or(false);
        let marker = if ordered {
            format!("{number}. ")
        } else {
            "- ".to_string()
        };
        let mut inner = Writer::default();
        for child in handle.children.borrow().iter() {
            inner.node(child, ctx);
        }
        let mut parts: Vec<String> = inner.blocks;
        if !inner.line.trim().is_empty() {
            parts.push(inner.line.trim().to_string());
        }
        let text = parts.join("\n");
        let pad = "  ".repeat(depth);
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("").trim();
        let mut out = format!("{pad}{marker}{first}");
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            // Nested lists come indented already; other lines continue the item.
            let rest = line.trim_start();
            let marker = rest.starts_with("- ")
                || rest
                    .split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            out.push('\n');
            if marker && line.starts_with(' ') {
                out.push_str(line);
            } else {
                out.push_str(&format!("{pad}  {rest}"));
            }
        }
        out
    }

    fn table(&mut self, handle: &Handle, ctx: &Ctx) {
        let rows: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        fn collect(
            writer: &mut Writer,
            handle: &Handle,
            ctx: &Ctx,
            rows: &Rc<RefCell<Vec<Vec<String>>>>,
        ) {
            for child in handle.children.borrow().iter() {
                if let NodeData::Element { name, .. } = &child.data {
                    match name.local.as_ref() {
                        "tr" => {
                            let mut cells = Vec::new();
                            for cell in child.children.borrow().iter() {
                                if let NodeData::Element { name, .. } = &cell.data
                                    && matches!(name.local.as_ref(), "td" | "th")
                                {
                                    let text = writer.inline_text(cell, ctx);
                                    cells.push(text.trim().replace('|', "\\|").replace('\n', " "));
                                }
                            }
                            rows.borrow_mut().push(cells);
                        }
                        _ => collect(writer, child, ctx, rows),
                    }
                }
            }
        }
        collect(self, handle, ctx, &rows);
        let rows = rows.borrow();
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return;
        }
        let line = |cells: &[String]| {
            let mut out = String::from("|");
            for col in 0..cols {
                out.push(' ');
                out.push_str(cells.get(col).map_or("", String::as_str));
                out.push_str(" |");
            }
            out
        };
        let mut lines = Vec::new();
        for (ix, row) in rows.iter().enumerate() {
            lines.push(line(row));
            if ix == 0 {
                lines.push(format!("|{}", " --- |".repeat(cols)));
            }
        }
        self.blocks.push(lines.join("\n"));
    }

    fn finish(mut self) -> String {
        self.flush(&Ctx::default());
        self.blocks.join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_text_becomes_markdown() {
        let html = "<meta charset='utf-8'><h2>Plan</h2><p>Some <b>bold</b> and <i>italic</i> text with a <a href=\"https://e.com\">link</a> and <code>x()</code>.</p><ul><li>one</li><li>two<ul><li>inner</li></ul></li></ul><ol><li>a</li><li>b</li></ol><blockquote><p>quoted</p></blockquote>";
        assert_eq!(
            html_to_markdown(html),
            "## Plan\n\nSome **bold** and *italic* text with a [link](https://e.com) and `x()`.\n\n- one\n- two\n  - inner\n\n1. a\n2. b\n\n> quoted"
        );
    }

    #[test]
    fn styled_spans_and_tables() {
        let html = "<p><span style=\"font-weight:700\">Bold</span> plain</p><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>";
        assert_eq!(
            html_to_markdown(html),
            "**Bold** plain\n\n| A | B |\n| --- | --- |\n| 1 | 2 |"
        );
    }

    #[test]
    fn code_editor_html_is_not_formatting() {
        assert!(!has_formatting(
            "<div style=\"color: #d4d4d4;\"><span style=\"color: #569cd6;\">fn</span> main</div>"
        ));
        assert!(has_formatting("<p>x <strong>y</strong></p>"));
    }
}
