//! The WebAssembly side: the `blocks-editor` world over [`crate::session::Session`], with the
//! `mermaid` feature the `figure` world over the diagram renderer, or with the `export` feature
//! the `exporter` world over [`crate::export`].

#[cfg(feature = "export")]
mod exporter {
    wit_bindgen::generate!({ path: "../../crates/margin/wit", world: "exporter" });

    use exports::margin::ext::document_export as wit;
    use margin::ext::host;

    use crate::export::{self, Capture, Output};

    struct Component;

    /// The core's `host` import, as the exporter's [`export::Host`].
    struct Core;

    impl export::Host for Core {
        fn read(&self, path: &str) -> Result<Vec<u8>, String> {
            host::read(path)
        }

        fn figure(&self, lang: &str, source: &str, dark: bool) -> Result<String, String> {
            host::figure(lang, source, dark)
        }

        fn highlight(&self, lang: &str, code: &str) -> Option<Vec<Capture>> {
            host::highlight(lang, code).map(|captures| {
                captures
                    .into_iter()
                    .map(|c| Capture {
                        start: c.start as usize,
                        end: c.end as usize,
                        name: c.name,
                    })
                    .collect()
            })
        }
    }

    impl wit::Guest for Component {
        fn export(request: wit::Request) -> Result<wit::Output, String> {
            let done = export::export(
                &Core,
                &export::Request {
                    format: &request.format,
                    text: &request.text,
                    name: &request.name,
                    light: &request.light,
                    dark: &request.dark,
                },
            )?;
            Ok(match done {
                Output::Page { markup, warnings } => wit::Output::File(wit::File {
                    bytes: markup.into_bytes(),
                    warnings,
                    script_hashes: Vec::new(),
                }),
                Output::Print { markup, warnings } => {
                    wit::Output::Print(wit::Page { markup, warnings })
                }
            })
        }
    }

    export!(Component);
}

#[cfg(not(any(feature = "mermaid", feature = "export")))]
mod editor {
    wit_bindgen::generate!({ path: "../../crates/margin/wit", world: "blocks-editor" });

    use std::cell::RefCell;

    use exports::margin::ext::blocks as wit;
    use margin_blocks as mb;
    use margin_blocks::edit::Change;

    use crate::session;
    use crate::table::TableOp;

    struct Component;

    pub struct Session(RefCell<session::Session>);

    impl exports::margin::ext::blocks::Guest for Component {
        type Session = Session;
    }

    use mb as doc;

    fn style(s: doc::Style) -> wit::Style {
        wit::Style {
            bold: s.bold,
            italic: s.italic,
            strike: s.strike,
            code: s.code,
            link: s.link,
            quiet: s.quiet,
        }
    }

    fn range(r: &std::ops::Range<usize>) -> wit::Range {
        wit::Range {
            start: r.start as u32,
            end: r.end as u32,
        }
    }

    fn field(f: &doc::Field) -> wit::Field {
        wit::Field {
            text: f.text.clone(),
            segs: f
                .segs
                .iter()
                .map(|s| wit::Seg {
                    display: range(&s.display),
                    source: range(&s.source),
                    verbatim: s.verbatim,
                })
                .collect(),
            spans: f
                .spans
                .iter()
                .map(|s| wit::Span {
                    range: range(&s.range),
                    style: style(s.style),
                    url: s.url.clone(),
                })
                .collect(),
            wraps: f
                .wraps
                .iter()
                .map(|w| wit::Wrap {
                    kind: match w.kind {
                        doc::WrapKind::Bold => wit::WrapKind::Bold,
                        doc::WrapKind::Italic => wit::WrapKind::Italic,
                        doc::WrapKind::Strike => wit::WrapKind::Strike,
                        doc::WrapKind::Code => wit::WrapKind::Code,
                        doc::WrapKind::Link => wit::WrapKind::Link,
                        doc::WrapKind::Image => wit::WrapKind::Image,
                    },
                    display: range(&w.display),
                    source: range(&w.source),
                })
                .collect(),
            empty_at: f.empty_at as u32,
        }
    }

    fn block(b: &doc::Block) -> wit::Block {
        let kind = match &b.kind {
            doc::Kind::Paragraph => wit::Kind::Paragraph,
            doc::Kind::Heading(n) => wit::Kind::Heading(*n),
            doc::Kind::Item {
                ordered,
                marker,
                task,
            } => wit::Kind::Item(wit::Item {
                ordered: *ordered,
                marker: marker.clone(),
                task: task.as_ref().map(|(checked, source)| wit::Task {
                    checked: *checked,
                    source: range(source),
                }),
            }),
            doc::Kind::Code { fenced, lang } => wit::Kind::Code(wit::Code {
                fenced: *fenced,
                lang: lang.clone(),
            }),
            doc::Kind::Table { aligns, rows } => wit::Kind::Table(wit::Table {
                aligns: aligns
                    .iter()
                    .map(|a| match a {
                        doc::Align::Left => wit::Align::Left,
                        doc::Align::Center => wit::Align::Center,
                        doc::Align::Right => wit::Align::Right,
                    })
                    .collect(),
                rows: rows.iter().map(|r| *r as u32).collect(),
            }),
            doc::Kind::Rule => wit::Kind::Rule,
            doc::Kind::Image { src, alt } => wit::Kind::Image(wit::Image {
                src: src.clone(),
                alt: alt.clone(),
            }),
            doc::Kind::Raw { label } => wit::Kind::Raw((*label).to_string()),
            doc::Kind::Empty => wit::Kind::Empty,
        };
        wit::Block {
            kind,
            range: range(&b.range),
            quote: b.quote as u32,
            indent: b.indent as u32,
            fields: b.fields.iter().map(field).collect(),
            gap_before: b.gap_before,
        }
    }

    fn splice(s: session::Splice) -> wit::Splice {
        wit::Splice {
            first: s.first as u32,
            removed: s.removed as u32,
            blocks: s.blocks.iter().map(block).collect(),
            shift: s.shift as i32,
        }
    }

    fn selection(s: &wit::Selection) -> session::Selection {
        session::Selection {
            anchor: s.anchor as usize,
            head: s.head as usize,
            field_start: s.hint.as_ref().map(|h| h.field_start as usize),
        }
    }

    fn wrap_kind(k: wit::WrapKind) -> mb::WrapKind {
        match k {
            wit::WrapKind::Bold => mb::WrapKind::Bold,
            wit::WrapKind::Italic => mb::WrapKind::Italic,
            wit::WrapKind::Strike => mb::WrapKind::Strike,
            wit::WrapKind::Code => mb::WrapKind::Code,
            wit::WrapKind::Link => mb::WrapKind::Link,
            wit::WrapKind::Image => mb::WrapKind::Image,
        }
    }

    fn action(a: wit::Action) -> session::Action {
        match a {
            wit::Action::Typed(text) => session::Action::Typed(text),
            wit::Action::Enter => session::Action::Enter,
            wit::Action::Backspace => session::Action::Backspace,
            wit::Action::Delete => session::Action::Delete,
            wit::Action::DeleteWord => session::Action::DeleteWord,
            wit::Action::Tab(outdent) => session::Action::Tab { outdent },
            wit::Action::Wrap(w) => session::Action::Wrap {
                kind: wrap_kind(w.kind),
                url: w.url,
            },
            wit::Action::ToggleTask(at) => session::Action::ToggleTask(at as usize),
            wit::Action::MoveBlock(m) => session::Action::MoveBlock {
                source: m.source as usize,
                target: m.target as usize,
                after: m.after,
            },
            wit::Action::Table(t) => session::Action::Table {
                at: t.at as usize,
                op: match t.op {
                    wit::TableOp::InsertRow(at) => TableOp::InsertRow { at: at as usize },
                    wit::TableOp::InsertColumn(at) => TableOp::InsertColumn { at: at as usize },
                    wit::TableOp::DeleteRow(row) => TableOp::DeleteRow { row: row as usize },
                    wit::TableOp::DeleteColumn(col) => TableOp::DeleteColumn { col: col as usize },
                    wit::TableOp::Align(a) => TableOp::Align {
                        col: a.column as usize,
                        align: match a.align {
                            wit::Align::Left => mb::Align::Left,
                            wit::Align::Center => mb::Align::Center,
                            wit::Align::Right => mb::Align::Right,
                        },
                    },
                },
                from: (t.row as usize, t.column as usize),
            },
            wit::Action::InsertAfter(at) => session::Action::InsertAfter(at as usize),
            wit::Action::Paste(p) => session::Action::Paste(session::PasteInput {
                plain: p.plain,
                html: p.html,
                match_style: p.match_style,
                image: p.image,
            }),
            wit::Action::Choose(c) => session::Action::Choose(session::Choice {
                id: c.id,
                anchor: c.anchor as usize,
                caret: c.caret as usize,
                file: c.file,
            }),
        }
    }

    fn hint(start: Option<usize>) -> Option<wit::Hint> {
        start.map(|s| wit::Hint {
            field_start: s as u32,
        })
    }

    fn edit_result(e: session::EditResult) -> wit::EditResult {
        wit::EditResult {
            changes: e
                .changes
                .into_iter()
                .map(|Change { range, text }| wit::Change {
                    range: wit::Range {
                        start: range.start as u32,
                        end: range.end as u32,
                    },
                    text,
                })
                .collect(),
            caret: e.caret as u32,
            select_back: e.select_back as u32,
            hint: hint(e.field_start),
            keep_selection: e.keep_selection,
            own_step: e.own_step,
        }
    }

    fn outcome(o: session::Outcome) -> wit::InputResult {
        wit::InputResult {
            edit: o.edit.map(edit_result),
            caret_to: o.caret_to.map(|(offset, h)| wit::CaretMove {
                offset: offset as u32,
                hint: hint(h),
            }),
            popover: o.popover.map(|p| wit::Popover {
                anchor: p.anchor as u32,
                items: p
                    .items
                    .into_iter()
                    .map(|i| wit::PopoverItem {
                        id: i.id.to_string(),
                        label: i.label.to_string(),
                        hint: i.hint.to_string(),
                        icon: i.icon.to_string(),
                        keywords: i.keywords.iter().map(|k| k.to_string()).collect(),
                        wants_image: i.wants_image,
                    })
                    .collect(),
            }),
            on_undo: o.on_undo.map(edit_result),
        }
    }

    impl exports::margin::ext::blocks::GuestSession for Session {
        fn new(text: String) -> Self {
            Session(RefCell::new(session::Session::new(&text)))
        }

        fn parse(&self) -> Vec<wit::Block> {
            self.0.borrow_mut().parse().iter().map(block).collect()
        }

        fn edit(&self, change: wit::Change) -> wit::Splice {
            let range = change.range.start as usize..change.range.end as usize;
            splice(self.0.borrow_mut().edit(range, &change.text))
        }

        fn input(&self, input: wit::Input) -> wit::InputReply {
            let reply = self.0.borrow_mut().input(session::Input {
                action: action(input.action),
                default: input.default.map(|d| session::Applied {
                    range: d.range.start as usize..d.range.end as usize,
                    text: d.text,
                }),
                before: selection(&input.before),
                after: selection(&input.after),
            });
            wit::InputReply {
                splice: splice(reply.splice),
                outcome: outcome(reply.outcome),
            }
        }
    }

    export!(Component);
}

#[cfg(feature = "mermaid")]
mod figure {
    wit_bindgen::generate!({ path: "../../crates/margin/wit", world: "figure" });

    use std::collections::HashMap;
    use std::sync::Mutex;

    use merman::theme::{Appearance, ThemeDocument, ThemeSelection};
    use serde::Deserialize;

    struct Component;

    /// The app's colours and fonts for a diagram, as the core sends them.
    #[derive(Deserialize)]
    struct Theme {
        dark: bool,
        node: String,
        container: String,
        callout: String,
        emphasis: String,
        text: String,
        muted: String,
        border: String,
        connector: String,
        guide: String,
        accent: String,
        sans: Vec<String>,
        mono: Vec<String>,
        size: f32,
    }

    impl Theme {
        /// The merman theme document: the Monograph forms with the app's colours and fonts.
        fn document(&self) -> serde_json::Value {
            let colors = serde_json::json!({
                "seed": {
                    "canvas": "transparent",
                    "surface": self.node,
                    "ink": self.text,
                    "accent": self.accent,
                    "callout": self.callout,
                },
                "roles": {
                    "surface.container": self.container,
                    "surface.emphasis": self.emphasis,
                    "stroke.border": self.border,
                    "stroke.connector": self.connector,
                    "stroke.guide": self.guide,
                    "text.muted": self.muted,
                    "text.callout": self.text,
                    "text.on_emphasis": self.text,
                },
            });
            let appearance = if self.dark { "dark" } else { "light" };
            serde_json::json!({
                "schema_version": 2,
                "id": "margin",
                "name": "Margin",
                "extends": "monograph",
                "default_appearance": appearance,
                "typography": {
                    "sans": self.sans,
                    "mono": self.mono,
                    "body_family": "sans",
                    "title_family": "sans",
                    "code_family": "mono",
                    "base_size_px": self.size,
                    "title_weight": 600,
                    "label_weight": 400,
                },
                "appearances": { appearance: colors },
            })
        }
    }

    /// A measured line: text, font family, size in 64ths of a pixel, weight and style.
    type MeasureKey = (String, String, u32, String, String);

    impl exports::margin::ext::diagram::Guest for Component {
        fn render(source: String, theme: String) -> Result<String, String> {
            let theme: Theme =
                serde_json::from_str(&theme).map_err(|e| format!("the diagram theme: {e}"))?;
            let document: ThemeDocument = serde_json::from_value(theme.document())
                .map_err(|e| format!("the diagram theme does not match the renderer: {e}"))?;
            let appearance = if theme.dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
            let selection =
                ThemeSelection::document(document, Some(appearance)).map_err(|e| e.to_string())?;
            // Each label is measured by the core, so the boxes fit the text as it is drawn.
            let memo: Mutex<HashMap<MeasureKey, Option<f64>>> = Mutex::default();
            let renderer = merman::Renderer::builder()
                .with_native_theme(selection)
                .with_line_width_measurer(move |text, style| {
                    let family = style.font_family.clone().unwrap_or_default();
                    let weight = style.font_weight.clone().unwrap_or_else(|| "normal".into());
                    let font_style = style.font_style.clone().unwrap_or_else(|| "normal".into());
                    let key = (
                        text.to_string(),
                        family,
                        (style.font_size * 64.) as u32,
                        weight,
                        font_style,
                    );
                    if let Ok(memo) = memo.lock()
                        && let Some(hit) = memo.get(&key)
                    {
                        return *hit;
                    }
                    let width = margin::ext::metrics::measure(
                        text,
                        &key.1,
                        style.font_size,
                        &key.3,
                        &key.4,
                    )
                    .filter(|w| w.is_finite() && *w >= 0.);
                    if let Ok(mut memo) = memo.lock() {
                        memo.insert(key, width);
                    }
                    width
                })
                .build()
                .map_err(|_| "the renderer did not accept its settings".to_string())?;
            renderer
                .render_svg_with(
                    &source,
                    renderer.default_svg_request(),
                    merman::OperationControl::new(),
                )
                .map(|o| o.svg().to_string())
                .map_err(|e| e.to_string())
        }
    }

    export!(Component);
}
