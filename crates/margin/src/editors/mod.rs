//! Built-in editors and the registry that picks one per file.
//!
//! The registry maps a file to an [`EditorSpec`]. Extension editors are
//! another [`EditorKind`], registered from the extensions Margin found.

pub mod markdown;
mod media;
mod text;

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use gpui::SharedString;

use crate::extensions::manifest::FileEditor;

pub use media::{MediaKind, PREVIEW_EXTENSIONS, is_unplayable_media, media_kind};
pub use text::{MarkdownMode, TextEditor, TextEditorEvent};

/// The text a code editor should highlight, as a gpui-component language name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    Markdown,
    /// HTML, with a rendered mode next to the source.
    Html,
    /// Source in the language with this id, which an extension contributes. In an entry of the
    /// registry the empty id stands for "the language of the file", worked out when a path is
    /// resolved.
    Code(&'static str),
    Plain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorKind {
    /// A built-in GPUI text editor.
    Text(TextKind),
    /// An extension editor, by its index in [`crate::extensions::ExtensionHost::editors`].
    Extension(usize),
    /// The built-in media preview, for an image, video or audio file no installed editor opens.
    Preview(MediaKind),
    /// No loaded editor handles this file, but the catalog has an extension that does. The
    /// spec's `id` is the extension's id, and the tab shows its install card.
    Install,
    /// No editor handles this file yet.
    Unsupported,
}

/// What the registry picked for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorSpec {
    /// Stable id of the editor, for logs and the session file.
    pub id: SharedString,
    pub kind: EditorKind,
}

/// The editor ids of the editors that moved into the default extensions, with the ids they had
/// when they were built in. A saved `opens_with` choice names either one.
const EDITOR_ID_GROUPS: [&[&str]; 4] = [
    &["markdown", "markdown.editor"],
    &["html", "html.editor"],
    &["preview", "media.viewer"],
    &[
        "code.editor",
        "rust",
        "toml",
        "toml-lock",
        "json",
        "javascript",
        "typescript",
        "tsx",
        "python",
        "shell",
    ],
];

/// Whether editor ids `a` and `b` name the same editor: equal, or the old and the new id of an
/// editor that moved into an extension.
pub fn same_editor(a: &str, b: &str) -> bool {
    a == b
        || EDITOR_ID_GROUPS
            .iter()
            .any(|group| group.contains(&a) && group.contains(&b))
}

struct Entry {
    id: SharedString,
    extensions: Vec<String>,
    /// File names matched exactly, for files without an extension.
    file_names: Vec<String>,
    kind: EditorKind,
}

/// Maps file extensions to editors. Built-in entries come first; later
/// registrations win, so an extension editor can take over a type.
pub struct EditorRegistry {
    entries: Vec<Entry>,
    /// The languages extensions contribute, first loaded first.
    languages: Vec<LanguageEntry>,
}

/// Which files a language is, for the highlighting of a code editor.
struct LanguageEntry {
    id: &'static str,
    extensions: Vec<String>,
    file_names: Vec<String>,
}

impl Default for EditorRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl EditorRegistry {
    /// The editors the core itself has: Markdown and the HTML source. Code and every other
    /// language come from extensions ([`Self::with_extensions`]), and a text file nothing claims
    /// opens as plain text.
    pub fn builtin() -> Self {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        Self {
            entries: vec![
                Entry {
                    id: "markdown".into(),
                    extensions: names(&["md", "markdown"]),
                    file_names: Vec::new(),
                    kind: EditorKind::Text(TextKind::Markdown),
                },
                Entry {
                    id: "html".into(),
                    extensions: names(&["html", "htm"]),
                    file_names: Vec::new(),
                    kind: EditorKind::Text(TextKind::Html),
                },
            ],
            languages: Vec::new(),
        }
    }

    /// Registers extension editors, each with its index in the extension host, after the
    /// built-in ones, so they win for their types. A later one wins over an earlier one.
    pub fn with_extensions(mut self, editors: &[(usize, Arc<FileEditor>)]) -> Self {
        use crate::extensions::manifest::ExtensionType;
        for (index, editor) in editors {
            for language in &editor.languages {
                if !self.languages.iter().any(|l| l.id == language.id) {
                    self.languages.push(LanguageEntry {
                        id: crate::languages::intern(&language.id),
                        extensions: language.extensions.clone(),
                        file_names: language.file_names.clone(),
                    });
                }
            }
            match editor.kind {
                ExtensionType::Surface => self.entries.push(Entry {
                    id: editor.id.clone().into(),
                    extensions: editor.extensions.clone(),
                    file_names: editor.file_names.clone(),
                    kind: EditorKind::Extension(*index),
                }),
                // An editor of a component extension that has no module shows the text in the
                // core's text editor, in the language of the file.
                ExtensionType::Component if editor.text && editor.component.is_none() => {
                    self.entries.push(Entry {
                        id: editor.id.clone().into(),
                        extensions: editor.extensions.clone(),
                        file_names: editor.file_names.clone(),
                        kind: EditorKind::Text(TextKind::Code("")),
                    })
                }
                // Other component editors and the web editors get their own kinds with their
                // runtimes. The HTML extension's page is chosen for `TextKind::Html`.
                _ => {}
            }
        }
        self
    }

    /// The id of the language `path` is, from the contributions of the loaded extensions.
    pub fn language_of(&self, path: &Path) -> Option<&'static str> {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        self.languages
            .iter()
            .find(|l| {
                l.file_names.iter().any(|n| n == file_name)
                    || extension
                        .as_deref()
                        .is_some_and(|ext| l.extensions.iter().any(|e| e == ext))
            })
            .map(|l| l.id)
    }

    /// The editor `entry` is for `path`: a code entry names the language of the file, and a file
    /// whose language no extension contributes shows as plain text.
    fn spec(&self, entry: &Entry, path: &Path) -> EditorSpec {
        let kind = match entry.kind {
            EditorKind::Text(TextKind::Code("")) => match self.language_of(path) {
                Some(language) => EditorKind::Text(TextKind::Code(language)),
                None => EditorKind::Text(TextKind::Plain),
            },
            other => other,
        };
        EditorSpec {
            id: entry.id.clone(),
            kind,
        }
    }

    /// Every entry as its id, the file extensions it claims and its kind, built-in ones first.
    pub fn claims(&self) -> Vec<(SharedString, Vec<String>, EditorKind)> {
        self.entries
            .iter()
            .map(|e| (e.id.clone(), e.extensions.clone(), e.kind))
            .collect()
    }

    /// [`Self::resolve_claimed`], but the entry with id `prefer` wins when it claims `path`
    /// too: the person's "Opens with" choice for the type.
    pub fn resolve_preferred(
        &self,
        path: &Path,
        bytes: Option<&[u8]>,
        prefer: Option<&str>,
    ) -> Option<EditorSpec> {
        if let Some(prefer) = prefer {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            let chosen = self.entries.iter().rev().find(|entry| {
                same_editor(&entry.id, prefer)
                    && (entry.file_names.iter().any(|n| n == file_name)
                        || extension
                            .as_deref()
                            .is_some_and(|ext| entry.extensions.iter().any(|e| e == ext)))
            });
            if let Some(entry) = chosen
                && (!matches!(entry.kind, EditorKind::Text(_)) || bytes.is_none_or(is_text))
            {
                return Some(self.spec(entry, path));
            }
        }
        self.resolve_claimed(path, bytes)
    }

    /// Picks the editor for `path`. `bytes` is the file content when known;
    /// a file no entry claims opens as plain text when it is valid UTF-8.
    pub fn resolve(&self, path: &Path, bytes: Option<&[u8]>) -> EditorSpec {
        self.resolve_claimed(path, bytes)
            .unwrap_or_else(|| match bytes {
                Some(bytes) if is_text(bytes) => EditorSpec {
                    id: "plain".into(),
                    kind: EditorKind::Text(TextKind::Plain),
                },
                _ => EditorSpec {
                    id: "none".into(),
                    kind: EditorKind::Unsupported,
                },
            })
    }

    /// The editor an entry names for `path`, or `None` when no entry claims it (and
    /// [`Self::resolve`] falls back to plain text or no editor).
    pub fn resolve_claimed(&self, path: &Path, bytes: Option<&[u8]>) -> Option<EditorSpec> {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let hit = self.entries.iter().rev().find(|entry| {
            entry.file_names.iter().any(|n| n == file_name)
                || extension
                    .as_deref()
                    .is_some_and(|ext| entry.extensions.iter().any(|e| e == ext))
        });
        if let Some(entry) = hit {
            // A built-in text editor cannot show binary content.
            let is_text_editor = matches!(entry.kind, EditorKind::Text(_));
            if !is_text_editor || bytes.is_none_or(is_text) {
                return Some(self.spec(entry, path));
            }
        }
        None
    }
}

/// UTF-8 without NUL bytes counts as text. A character cut off at the very
/// end is accepted, so the first few KiB of a file can be checked alone.
pub fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
        && match std::str::from_utf8(bytes) {
            Ok(_) => true,
            Err(err) => err.error_len().is_none(),
        }
}

/// The narrow seam the agent core reads and edits a text document through.
/// Offsets are UTF-8 byte offsets into the document text.
pub trait TextDocument {
    /// The whole current text, including unsaved edits.
    fn text(&self, cx: &gpui::App) -> String;
    /// The person's current selection. Empty when it is only a caret.
    fn selection(&self, cx: &gpui::App) -> Range<usize>;
    /// Replaces `range` with `text` as one undoable edit. Fails when the
    /// range is out of bounds or splits a character.
    fn replace_range(
        &self,
        range: Range<usize>,
        text: &str,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> anyhow::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(path: &str, bytes: Option<&[u8]>) -> EditorKind {
        registry().resolve(Path::new(path), bytes).kind
    }

    /// The editors and languages of the Code and HTML extensions, as the fixtures in `fixtures/extensions` describe them.
    #[allow(clippy::unwrap_used)]
    fn code_editors() -> Vec<(usize, Arc<FileEditor>)> {
        ["html", "code"]
            .iter()
            .flat_map(|name| {
                let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("fixtures/extensions")
                    .join(name);
                crate::extensions::manifest::load_extension(&folder).unwrap()
            })
            .map(|e| (1, Arc::new(e)))
            .collect()
    }

    fn registry() -> EditorRegistry {
        EditorRegistry::builtin().with_extensions(&code_editors())
    }

    #[test]
    fn old_and_new_editor_ids_name_the_same_editor() {
        assert!(same_editor("markdown", "markdown.editor"));
        assert!(same_editor("preview", "media.viewer"));
        assert!(same_editor("rust", "code.editor"));
        assert!(same_editor("python", "code.editor"));
        assert!(same_editor("html.editor", "html"));
        assert!(!same_editor("markdown", "html.editor"));
        assert!(!same_editor("wordcraft.document", "markdown.editor"));
        // A saved choice from before the move still picks the editor that opens the type.
        let registry = registry();
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.md"), Some(b"# Hi"), Some("markdown.editor"))
                .map(|s| s.kind),
            Some(EditorKind::Text(TextKind::Markdown))
        );
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.rs"), Some(b"fn x() {}"), Some("code.editor"))
                .map(|s| s.kind),
            Some(EditorKind::Text(TextKind::Code("rust")))
        );
    }

    #[test]
    fn markdown_and_code_by_extension() {
        assert_eq!(kind("a.md", None), EditorKind::Text(TextKind::Markdown));
        assert_eq!(
            kind("A.MARKDOWN", None),
            EditorKind::Text(TextKind::Markdown)
        );
        assert_eq!(kind("index.html", None), EditorKind::Text(TextKind::Html));
        assert_eq!(kind("OLD.HTM", None), EditorKind::Text(TextKind::Html));
        for (path, language) in [
            ("x.rs", "rust"),
            ("Cargo.toml", "toml"),
            ("Cargo.lock", "toml"),
            ("p.json", "json"),
            ("a.js", "javascript"),
            ("a.ts", "typescript"),
            ("a.tsx", "tsx"),
            ("a.py", "python"),
            ("run.sh", "bash"),
            (".zshrc", "bash"),
        ] {
            assert_eq!(
                kind(path, None),
                EditorKind::Text(TextKind::Code(language)),
                "{path}"
            );
        }
    }

    #[test]
    fn unknown_text_is_plain_and_binary_is_unsupported() {
        assert_eq!(
            kind("notes.txt", Some(b"hello")),
            EditorKind::Text(TextKind::Plain)
        );
        assert_eq!(
            kind("LICENSE", Some(b"MIT")),
            EditorKind::Text(TextKind::Plain)
        );
        assert_eq!(
            kind("budget.xlsx", Some(b"PK\x03\x04\0\0")),
            EditorKind::Unsupported
        );
        assert_eq!(kind("budget.xlsx", None), EditorKind::Unsupported);
        // A .rs file with binary content cannot open in the text editor.
        assert_eq!(kind("x.rs", Some(&[0xff, 0x00])), EditorKind::Unsupported);
    }

    #[test]
    fn extension_editors_take_their_types() {
        let board = Arc::new(FileEditor {
            id: "figcraft.board".into(),
            extension: "figcraft".into(),
            label: "Boards".into(),
            extensions: vec!["figcraft".into(), "jam".into()],
            file_names: Vec::new(),
            writes: vec!["figcraft".into()],
            executable: "bin/figcraft-margin".into(),
            tools: Vec::new(),
            create: Vec::new(),

            ..Default::default()
        });
        let registry = EditorRegistry::builtin().with_extensions(&[(3, board)]);
        let spec = registry.resolve(Path::new("retro.FIGCRAFT"), Some(b"PK\x03\x04\0"));
        assert_eq!(spec.kind, EditorKind::Extension(3));
        assert_eq!(spec.id, "figcraft.board");
        assert_eq!(
            registry.resolve(Path::new("retro.jam"), None).kind,
            EditorKind::Extension(3)
        );
        assert_eq!(
            registry.resolve(Path::new("a.md"), None).kind,
            EditorKind::Text(TextKind::Markdown)
        );
    }

    #[test]
    fn opens_with_picks_among_the_editors_for_a_type() {
        let editor = |id: &str, ext: &str| {
            Arc::new(FileEditor {
                id: id.into(),
                extension: id.split('.').next().unwrap_or(id).into(),
                label: id.into(),
                extensions: vec![ext.into()],
                file_names: Vec::new(),
                writes: Vec::new(),
                executable: format!("bin/{id}").into(),
                tools: Vec::new(),
                create: Vec::new(),

                ..Default::default()
            })
        };
        let registry = EditorRegistry::builtin().with_extensions(&[
            (0, editor("wordcraft.document", "rtf")),
            (1, editor("rtfpad.editor", "rtf")),
            (2, editor("mdpro.editor", "md")),
        ]);
        let path = Path::new("letter.rtf");
        // Without a choice, the last one registered wins.
        assert_eq!(
            registry.resolve_preferred(path, None, None).map(|s| s.kind),
            Some(EditorKind::Extension(1))
        );
        assert_eq!(
            registry
                .resolve_preferred(path, None, Some("wordcraft.document"))
                .map(|s| s.kind),
            Some(EditorKind::Extension(0))
        );
        // A choice that does not open the type, or is gone, falls back to the default.
        assert_eq!(
            registry
                .resolve_preferred(path, None, Some("markdown"))
                .map(|s| s.kind),
            Some(EditorKind::Extension(1))
        );
        // A built-in can win back its type.
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.md"), Some(b"# Hi"), Some("markdown"))
                .map(|s| s.kind),
            Some(EditorKind::Text(TextKind::Markdown))
        );
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.md"), Some(b"# Hi"), None)
                .map(|s| s.kind),
            Some(EditorKind::Extension(2))
        );
    }

    #[test]
    fn invalid_utf8_is_not_text() {
        assert!(!is_text(&[0xc3, 0x28]));
        assert!(is_text("é".as_bytes()));
        // The first byte of "é" alone, as at the end of a file's first 8 KiB.
        assert!(is_text(&[b'a', 0xc3]));
    }
}
