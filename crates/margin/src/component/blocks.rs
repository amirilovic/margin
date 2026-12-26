//! The guest of a block editor (`blocks-editor` world), and any other that describes a
//! document as blocks. The core keeps the text and draws the blocks. The guest parses, and
//! answers what the person did.
//!
//! The core sends the worker two kinds of change: a replacement in the text, and an input (what
//! the person did, with the default edit the core already applied). Each is tagged with the text
//! version it produced. The worker answers once for everything that waits, with one step for
//! each change in order, so the core can apply every splice and only the answers for the newest
//! version.

use std::ops::Range;
use std::path::PathBuf;

use wasmtime::Store;
use wasmtime::component::{Component, ResourceAny};

use super::runtime::{Ctx, EDIT_DEADLINE, GuestError, OPEN_DEADLINE, Runtime};
use super::worker::Guest;

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "blocks-editor",
        additional_derives: [Clone, PartialEq],
    });
}

use bindings::BlocksEditor;
pub use bindings::exports::margin::ext::blocks as wit;

/// What the core tells the guest.
#[derive(Clone, Debug)]
pub struct Item {
    /// The text version this change produced.
    pub version: u64,
    pub change: Change,
}

#[derive(Clone, Debug)]
pub enum Change {
    /// The core replaced `range` with `text`.
    Edit { range: Range<usize>, text: String },
    /// The person did something. The core applied `input.default` already.
    Input(Box<wit::Input>),
}

/// What the guest did for one change.
#[derive(Clone, Debug)]
pub enum Step {
    /// A new instance read the whole text.
    Open {
        text: String,
        blocks: Vec<wit::Block>,
    },
    Edit {
        version: u64,
        splice: wit::Splice,
    },
    Input {
        version: u64,
        splice: wit::Splice,
        outcome: wit::InputResult,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub steps: Vec<Step>,
}

/// What every instance of the guest is made from.
#[derive(Clone)]
pub struct Env {
    pub id: String,
    pub version: String,
    /// The `.wasm` file.
    pub module: PathBuf,
}

pub struct BlocksGuest {
    real: Option<(BlocksEditor, ResourceAny)>,
    #[cfg(test)]
    fake: Option<fake::Session>,
}

fn classify(e: wasmtime::Error) -> GuestError {
    GuestError::classify(e, EDIT_DEADLINE)
}

impl Guest for BlocksGuest {
    type Change = Item;
    type Answer = Answer;
    type Env = Env;

    fn open(
        runtime: &Runtime,
        env: &Env,
        store: &mut Store<Ctx>,
        text: &str,
    ) -> Result<(Self, Answer), GuestError> {
        #[cfg(test)]
        if env.module.file_name().is_some_and(|n| n == fake::MODULE) {
            let (session, steps) = fake::Session::open(text);
            return Ok((
                Self {
                    real: None,
                    fake: Some(session),
                },
                steps,
            ));
        }
        let fail = |e: wasmtime::Error| GuestError::classify(e, OPEN_DEADLINE);
        let component: Component = runtime
            .load(&env.id, &env.version, &env.module)
            .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
        // Compiling a module the first time can take longer than the deadline: the clock for
        // the guest's own work starts now.
        store.set_epoch_deadline(super::runtime::ticks(OPEN_DEADLINE));
        let linker = runtime
            .linker()
            .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
        let bindings = BlocksEditor::instantiate(&mut *store, &component, &linker).map_err(fail)?;
        let session = bindings
            .margin_ext_blocks()
            .session()
            .call_constructor(&mut *store, text)
            .map_err(fail)?;
        let blocks = bindings
            .margin_ext_blocks()
            .session()
            .call_parse(&mut *store, session)
            .map_err(fail)?;
        Ok((
            Self {
                real: Some((bindings, session)),
                #[cfg(test)]
                fake: None,
            },
            Answer {
                steps: vec![Step::Open {
                    text: text.to_string(),
                    blocks,
                }],
            },
        ))
    }

    fn apply(&mut self, store: &mut Store<Ctx>, changes: &[Item]) -> Result<Answer, GuestError> {
        #[cfg(test)]
        if let Some(fake) = &mut self.fake {
            if fake::TRAP.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(GuestError::Trapped("the fake guest trapped".into()));
            }
            return Ok(fake.apply(changes));
        }
        let Some((bindings, resource)) = &self.real else {
            return Err(GuestError::Dead);
        };
        let mut steps = Vec::with_capacity(changes.len());
        for item in changes {
            let session = bindings.margin_ext_blocks().session();
            match &item.change {
                Change::Edit { range, text } => {
                    let change = wit::Change {
                        range: wit::Range {
                            start: range.start as u32,
                            end: range.end as u32,
                        },
                        text: text.clone(),
                    };
                    let splice = session
                        .call_edit(&mut *store, *resource, &change)
                        .map_err(classify)?;
                    steps.push(Step::Edit {
                        version: item.version,
                        splice,
                    });
                }
                Change::Input(input) => {
                    let reply = session
                        .call_input(&mut *store, *resource, input)
                        .map_err(classify)?;
                    steps.push(Step::Input {
                        version: item.version,
                        splice: reply.splice,
                        outcome: reply.outcome,
                    });
                }
            }
        }
        Ok(Answer { steps })
    }

    fn mirror(text: &mut String, item: &Item) {
        match &item.change {
            Change::Edit { range, text: with } => replace(text, range, with),
            Change::Input(input) => {
                if let Some(applied) = &input.default {
                    let range = applied.range.start as usize..applied.range.end as usize;
                    replace(text, &range, &applied.text);
                }
            }
        }
    }
}

fn replace(text: &mut String, range: &Range<usize>, with: &str) {
    let end = range.end.min(text.len());
    let start = range.start.min(end);
    if text.is_char_boundary(start) && text.is_char_boundary(end) {
        text.replace_range(start..end, with);
    }
}

fn range(r: wit::Range) -> Range<usize> {
    r.start as usize..r.end as usize
}

/// The labels a block parser gives raw blocks. Others show as `Raw`.
fn label(name: &str) -> &'static str {
    match name {
        // core-names: allow the label the block parser gives a raw block
        "HTML" => "HTML",
        // core-names: end
        "Front matter" => "Front matter",
        "Link references" => "Link references",
        _ => "Raw",
    }
}

/// The core's block of the guest's.
pub fn block(b: wit::Block) -> margin_blocks::Block {
    use margin_blocks as d;
    let kind = match b.kind {
        wit::Kind::Paragraph => d::Kind::Paragraph,
        wit::Kind::Heading(n) => d::Kind::Heading(n),
        wit::Kind::Item(i) => d::Kind::Item {
            ordered: i.ordered,
            marker: i.marker,
            task: i.task.map(|t| (t.checked, range(t.source))),
        },
        wit::Kind::Code(c) => d::Kind::Code {
            fenced: c.fenced,
            lang: c.lang,
        },
        wit::Kind::Table(t) => d::Kind::Table {
            aligns: t
                .aligns
                .into_iter()
                .map(|a| match a {
                    wit::Align::Left => d::Align::Left,
                    wit::Align::Center => d::Align::Center,
                    wit::Align::Right => d::Align::Right,
                })
                .collect(),
            rows: t.rows.into_iter().map(|r| r as usize).collect(),
        },
        wit::Kind::Rule => d::Kind::Rule,
        wit::Kind::Image(i) => d::Kind::Image {
            src: i.src,
            alt: i.alt,
        },
        wit::Kind::Raw(name) => d::Kind::Raw {
            label: label(&name),
        },
        wit::Kind::Empty => d::Kind::Empty,
    };
    d::Block {
        kind,
        range: range(b.range),
        quote: b.quote as usize,
        indent: b.indent as usize,
        fields: b.fields.into_iter().map(field).collect(),
        gap_before: b.gap_before,
    }
}

fn field(f: wit::Field) -> margin_blocks::Field {
    use margin_blocks as d;
    d::Field {
        text: f.text,
        segs: f
            .segs
            .into_iter()
            .map(|s| d::Seg {
                display: range(s.display),
                source: range(s.source),
                verbatim: s.verbatim,
            })
            .collect(),
        spans: f
            .spans
            .into_iter()
            .map(|s| d::Span {
                range: range(s.range),
                style: d::Style {
                    bold: s.style.bold,
                    italic: s.style.italic,
                    strike: s.style.strike,
                    code: s.style.code,
                    link: s.style.link,
                    quiet: s.style.quiet,
                },
                url: s.url,
            })
            .collect(),
        wraps: f
            .wraps
            .into_iter()
            .map(|w| d::Wrap {
                kind: match w.kind {
                    wit::WrapKind::Bold => d::WrapKind::Bold,
                    wit::WrapKind::Italic => d::WrapKind::Italic,
                    wit::WrapKind::Strike => d::WrapKind::Strike,
                    wit::WrapKind::Code => d::WrapKind::Code,
                    wit::WrapKind::Link => d::WrapKind::Link,
                    wit::WrapKind::Image => d::WrapKind::Image,
                },
                display: range(w.display),
                source: range(w.source),
            })
            .collect(),
        empty_at: f.empty_at as usize,
    }
}

/// A guest in plain Rust for the core's own tests: it parses one paragraph per line, answers
/// every input with what a test scripted, and counts nothing else.
#[cfg(test)]
pub mod fake {
    use std::sync::Mutex;

    use super::*;

    pub const MODULE: &str = "fake.module";

    type Script = Box<dyn FnMut(&wit::Input) -> wit::InputResult + Send>;

    static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);
    pub(super) static TRAP: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    /// The next change makes the guest trap.
    pub fn trap_next() {
        TRAP.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// What the next inputs are answered with. The default answer changes nothing.
    pub fn script(f: impl FnMut(&wit::Input) -> wit::InputResult + Send + 'static) {
        if let Ok(mut slot) = SCRIPT.lock() {
            *slot = Some(Box::new(f));
        }
    }

    pub fn nothing() -> wit::InputResult {
        wit::InputResult {
            edit: None,
            caret_to: None,
            popover: None,
            on_undo: None,
        }
    }

    pub fn env() -> Env {
        Env {
            id: "fake".into(),
            version: "1.0.0".into(),
            module: PathBuf::from(MODULE),
        }
    }

    pub struct Session {
        text: String,
        blocks: usize,
    }

    fn blocks(text: &str) -> Vec<wit::Block> {
        let mut out = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            let end = start + line.len();
            if let Some((alt, src)) = line
                .strip_prefix("![")
                .and_then(|rest| rest.strip_suffix(')'))
                .and_then(|rest| rest.split_once("]("))
            {
                out.push(wit::Block {
                    kind: wit::Kind::Image(wit::Image {
                        src: src.to_string(),
                        alt: alt.to_string(),
                    }),
                    range: wit::Range {
                        start: start as u32,
                        end: end as u32,
                    },
                    quote: 0,
                    indent: 0,
                    fields: Vec::new(),
                    gap_before: false,
                });
            } else if !line.is_empty() {
                let r = wit::Range {
                    start: start as u32,
                    end: end as u32,
                };
                out.push(wit::Block {
                    kind: wit::Kind::Paragraph,
                    range: r,
                    quote: 0,
                    indent: 0,
                    fields: vec![wit::Field {
                        text: line.to_string(),
                        segs: vec![wit::Seg {
                            display: wit::Range {
                                start: 0,
                                end: line.len() as u32,
                            },
                            source: r,
                            verbatim: true,
                        }],
                        spans: vec![wit::Span {
                            range: wit::Range {
                                start: 0,
                                end: line.len() as u32,
                            },
                            style: wit::Style {
                                bold: false,
                                italic: false,
                                strike: false,
                                code: false,
                                link: false,
                                quiet: false,
                            },
                            url: None,
                        }],
                        wraps: Vec::new(),
                        empty_at: start as u32,
                    }],
                    gap_before: false,
                });
            }
            start = end + 1;
        }
        out
    }

    impl Session {
        pub fn open(text: &str) -> (Self, Answer) {
            let all = blocks(text);
            let session = Self {
                text: text.to_string(),
                blocks: all.len(),
            };
            (
                session,
                Answer {
                    steps: vec![Step::Open {
                        text: text.to_string(),
                        blocks: all,
                    }],
                },
            )
        }

        fn splice(&mut self) -> wit::Splice {
            let all = blocks(&self.text);
            let splice = wit::Splice {
                first: 0,
                removed: self.blocks as u32,
                blocks: all.clone(),
                shift: 0,
            };
            self.blocks = all.len();
            splice
        }

        pub fn apply(&mut self, changes: &[Item]) -> Answer {
            let mut steps = Vec::new();
            for item in changes {
                match &item.change {
                    Change::Edit { range, text } => {
                        replace(&mut self.text, range, text);
                        steps.push(Step::Edit {
                            version: item.version,
                            splice: self.splice(),
                        });
                    }
                    Change::Input(input) => {
                        if let Some(d) = &input.default {
                            replace(
                                &mut self.text,
                                &(d.range.start as usize..d.range.end as usize),
                                &d.text,
                            );
                        }
                        let outcome = match SCRIPT
                            .lock()
                            .ok()
                            .and_then(|mut s| s.as_mut().map(|f| f(input)))
                        {
                            Some(outcome) => outcome,
                            None => nothing(),
                        };
                        steps.push(Step::Input {
                            version: item.version,
                            splice: self.splice(),
                            outcome,
                        });
                    }
                }
            }
            Answer { steps }
        }
    }
}
