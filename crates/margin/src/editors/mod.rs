//! The editor registry, which picks one editor per file.
//!
//! The registry maps a file to an [`EditorSpec`]. It starts empty and is filled from the
//! manifests of the extensions Margin found: every editor, whatever its type, registers the same
//! way. A file nothing claims opens as plain text, or in no editor.

pub mod blocks;
mod figure_view;
mod media;
mod text;

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use gpui::SharedString;

use crate::extensions::manifest::FileEditor;
use crate::file_types::FileTypeDecl;

pub use figure_view::FigureView;
pub use media::{MagicTest, MediaKind, magic_matches};
#[cfg(test)]
pub use text::WEB_VIEW_FOR_TEST;
pub use text::{TextEditor, TextEditorEvent, ViewMode};

/// The text a code editor should highlight, as a gpui-component language name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    /// Source in the language with this id, which an extension contributes, laid out as code:
    /// line numbers, no soft wrap, indent guides. In an entry of the registry the empty id
    /// stands for "the language of the file", worked out when a path is resolved.
    Code(&'static str),
    /// Source in the language with this id, laid out as prose: a centred column, soft wrap, no
    /// line numbers. The editor's manifest asks for it with `textStyle: "prose"`. In an entry of
    /// the registry the empty id is worked out as for `Code`.
    Prose(&'static str),
    /// Plain text.
    Plain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorKind {
    /// A built-in GPUI text editor.
    Text(TextKind),
    /// An extension editor, by its index in [`crate::extensions::ExtensionHost::editors`].
    Extension(usize),
    /// The media view, an extension whose world is `margin:ext/media-view`. The kind is the
    /// one its manifest gives the type.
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
    /// For a text editor, the index of the extension editor that renders the text (blocks or a
    /// page) next to the source. `None`: the source is all there is.
    pub view: Option<usize>,
    /// For a text editor, the index of the extension editor that claimed the file, whether or
    /// not it has a view. It holds the file's export formats. `None` for any other kind.
    pub claimed_by: Option<usize>,
    /// For an extension editor that declares a Preview, the media kind the media view shows this
    /// file as. `None`: the file opens in the editor and the tab has no Preview.
    pub preview: Option<MediaKind>,
}

impl EditorSpec {
    /// A spec with no rendered view.
    pub fn new(id: impl Into<SharedString>, kind: EditorKind) -> Self {
        Self {
            id: id.into(),
            kind,
            view: None,
            claimed_by: None,
            preview: None,
        }
    }
}

/// The editor ids of the editors that moved into the default extensions, with the ids they had
/// when they were built in. A saved `opens_with` choice names either one. This is migration
/// data: no editor registers under an old id any more.
const EDITOR_ID_GROUPS: [&[&str]; 4] = [
    // core-names: allow migration data: editor ids saved by older versions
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
        // core-names: end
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
    /// For a text entry, the extension editor that renders the text.
    view: Option<usize>,
    /// For a text entry, the extension editor that registered it.
    claimed_by: Option<usize>,
    /// For a preview entry, the media types it shows. An extension of the entry that is not
    /// here is not claimed.
    media: Vec<MediaType>,
}

/// A type of a preview entry, from `contributes.fileTypes`.
struct MediaType {
    extension: String,
    kind: MediaKind,
    magic: Vec<Vec<MagicTest>>,
}

impl Entry {
    fn media_type(&self, extension: Option<&str>) -> Option<&MediaType> {
        let extension = extension?;
        self.media.iter().find(|m| m.extension == extension)
    }

    /// Whether the entry claims a file with this name and extension. A preview entry claims a
    /// file of a type with `magic` only when `head` is known and passes. With `check_magic`
    /// false the magic is not looked at.
    fn claims(
        &self,
        file_name: &str,
        extension: Option<&str>,
        head: Option<&[u8]>,
        check_magic: bool,
    ) -> bool {
        if matches!(self.kind, EditorKind::Preview(_)) {
            return self.media_type(extension).is_some_and(|m| {
                !check_magic
                    || m.magic.is_empty()
                    || head.is_some_and(|head| magic_matches(&m.magic, head))
            });
        }
        self.file_names.iter().any(|n| n == file_name)
            || extension.is_some_and(|ext| self.extensions.iter().any(|e| e == ext))
    }
}

/// Whether a component editor is the media view.
fn is_media_view(editor: &FileEditor) -> bool {
    editor
        .component
        .as_ref()
        .is_some_and(|c| c.world.starts_with("margin:ext/media-view@"))
}

/// The media types an editor shows: the types of its extension that give a media kind, for the
/// file extensions the editor opens.
fn media_types(editor: &FileEditor) -> Vec<MediaType> {
    let decls: &[FileTypeDecl] = &editor.file_types;
    editor
        .extensions
        .iter()
        .filter_map(|ext| {
            let decl = decls
                .iter()
                .rev()
                .find(|d| d.media.is_some() && d.extensions.contains(ext))?;
            Some(MediaType {
                extension: ext.clone(),
                kind: decl.media?,
                magic: decl.magic.clone(),
            })
        })
        .collect()
}

/// Maps file extensions to editors. Later registrations win, so an editor can take over a type.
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
        Self::empty()
    }
}

/// Whether a component editor is a blocks editor: its world is `margin:ext/blocks-editor`.
fn is_blocks_editor(editor: &FileEditor) -> bool {
    editor
        .component
        .as_ref()
        .is_some_and(|c| c.world.starts_with("margin:ext/blocks-editor@"))
}

impl EditorRegistry {
    /// A registry with no editors. Every editor is registered from a manifest
    /// ([`Self::with_extensions`]); a file nothing claims opens as plain text.
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            languages: Vec::new(),
        }
    }

    /// Registers the editors of the extensions, each with its index in the extension host. A
    /// later one wins over an earlier one. A text editor of a component extension with no module
    /// or with a blocks world, and a text editor of a web extension, open the text in the core's
    /// text editor; a blocks editor, a figure editor and a web editor also render it. Any other editor whose runtime the core does
    /// not have yet is skipped with a log line, and its types fall through.
    pub fn with_extensions(mut self, editors: &[(usize, Arc<FileEditor>)]) -> Self {
        use crate::extensions::manifest::{ExtensionType, TextStyle};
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
            let text_kind = match editor.text_style {
                TextStyle::Prose => TextKind::Prose(""),
                TextStyle::Code => TextKind::Code(""),
            };
            let text_entry = |view: Option<usize>| Entry {
                id: editor.id.clone().into(),
                extensions: editor.extensions.clone(),
                file_names: editor.file_names.clone(),
                kind: EditorKind::Text(text_kind),
                view,
                claimed_by: Some(*index),
                media: Vec::new(),
            };
            match editor.kind {
                ExtensionType::Surface => self.entries.push(Entry {
                    id: editor.id.clone().into(),
                    extensions: editor.extensions.clone(),
                    file_names: editor.file_names.clone(),
                    kind: EditorKind::Extension(*index),
                    view: None,
                    claimed_by: None,
                    // An editor with a Preview shows the types the media view can draw there.
                    media: if editor.preview_mode {
                        media_types(editor)
                    } else {
                        Vec::new()
                    },
                }),
                // An editor of a component extension that has no module shows the text in the
                // core's text editor, in the language of the file.
                ExtensionType::Component if editor.text && editor.component.is_none() => {
                    self.entries.push(text_entry(None))
                }
                // The media view is the last resort for its types: an editor of any other
                // extension that opens the same type comes before it, whatever loaded first.
                ExtensionType::Component if is_media_view(editor) => self.entries.insert(
                    0,
                    Entry {
                        id: editor.id.clone().into(),
                        extensions: editor.extensions.clone(),
                        file_names: Vec::new(),
                        kind: EditorKind::Preview(MediaKind::Image),
                        view: None,
                        claimed_by: None,
                        media: media_types(editor),
                    },
                ),
                // A figure editor draws the whole text through a figure module of its extension.
                // It comes before the blocks arm: every editor of an extension carries the
                // extension's own component, which can be a blocks editor.
                ExtensionType::Component if editor.text && editor.figure.is_some() => {
                    self.entries.push(text_entry(Some(*index)))
                }
                // A blocks editor parses and edits the text in blocks, which the core's text
                // editor shows next to the source.
                ExtensionType::Component if editor.text && is_blocks_editor(editor) => {
                    self.entries.push(text_entry(Some(*index)))
                }
                // A web editor of text shows the text as a page.
                ExtensionType::Web if editor.text => self.entries.push(text_entry(Some(*index))),
                _ => log::warn!(
                    "{}: the core cannot run this editor yet (a component editor needs a \
                     blocks-editor, text-editor or media-view world or a figure module, a web editor needs \
                     \"text\": true); its types fall through",
                    editor.id
                ),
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
            EditorKind::Text(TextKind::Prose("")) => {
                EditorKind::Text(TextKind::Prose(self.language_of(path).unwrap_or("text")))
            }
            EditorKind::Preview(fallback) => {
                let extension = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                EditorKind::Preview(
                    entry
                        .media_type(extension.as_deref())
                        .map_or(fallback, |m| m.kind),
                )
            }
            other => other,
        };
        let preview = match kind {
            EditorKind::Extension(_) => entry
                .media_type(
                    path.extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                )
                .map(|m| m.kind),
            _ => None,
        };
        EditorSpec {
            id: entry.id.clone(),
            kind,
            view: entry.view,
            claimed_by: entry.claimed_by,
            preview,
        }
    }

    /// Every entry as its id, the file extensions it claims and its kind, in registration order.
    pub fn claims(&self) -> Vec<(SharedString, Vec<String>, EditorKind)> {
        self.entries
            .iter()
            .map(|e| {
                let extensions = match e.kind {
                    EditorKind::Preview(_) => e.media.iter().map(|m| m.extension.clone()).collect(),
                    _ => e.extensions.clone(),
                };
                (e.id.clone(), extensions, e.kind)
            })
            .collect()
    }

    /// The id of the editor that opens `path` by default, whatever the first bytes of a file
    /// would say: the last entry that claims the type.
    pub fn default_editor_id(&self, path: &Path) -> Option<SharedString> {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.claims(file_name, extension.as_deref(), None, false))
            .map(|entry| entry.id.clone())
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
                    && entry.claims(file_name, extension.as_deref(), bytes, true)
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
                Some(bytes) if is_text(bytes) => {
                    EditorSpec::new("plain", EditorKind::Text(TextKind::Plain))
                }
                _ => EditorSpec::new("none", EditorKind::Unsupported),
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
        let hit = self
            .entries
            .iter()
            .rev()
            .find(|entry| entry.claims(file_name, extension.as_deref(), bytes, true));
        if let Some(entry) = hit {
            // The core's text editor cannot show binary content.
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
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn kind(path: &str, bytes: Option<&[u8]>) -> EditorKind {
        registry().resolve(Path::new(path), bytes).kind
    }

    /// The editors and languages of the Markdown, HTML and Code extensions, as the fixtures in
    /// `fixtures/extensions` describe them.
    #[allow(clippy::unwrap_used)]
    fn code_editors() -> Vec<(usize, Arc<FileEditor>)> {
        ["markdown", "html", "code"]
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
        EditorRegistry::empty().with_extensions(&code_editors())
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
            Some(EditorKind::Text(TextKind::Prose("markdown")))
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
        assert_eq!(
            kind("a.md", None),
            EditorKind::Text(TextKind::Prose("markdown"))
        );
        assert_eq!(
            kind("A.MARKDOWN", None),
            EditorKind::Text(TextKind::Prose("markdown"))
        );
        assert_eq!(
            kind("index.html", None),
            EditorKind::Text(TextKind::Code("html"))
        );
        assert_eq!(
            kind("OLD.HTM", None),
            EditorKind::Text(TextKind::Code("html"))
        );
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
        let mut editors = code_editors();
        editors.push((3, board));
        let registry = EditorRegistry::empty().with_extensions(&editors);
        let spec = registry.resolve(Path::new("retro.FIGCRAFT"), Some(b"PK\x03\x04\0"));
        assert_eq!(spec.kind, EditorKind::Extension(3));
        assert_eq!(spec.id, "figcraft.board");
        assert_eq!(
            registry.resolve(Path::new("retro.jam"), None).kind,
            EditorKind::Extension(3)
        );
        assert_eq!(
            registry.resolve(Path::new("a.md"), None).kind,
            EditorKind::Text(TextKind::Prose("markdown"))
        );
    }

    #[test]
    fn a_text_entry_records_the_editor_that_claimed_it_with_or_without_a_view() {
        use crate::extensions::manifest::{ComponentSpec, ExtensionType, TextStyle};
        let text_editor = |id: &str, ext: &str, component: bool| {
            Arc::new(FileEditor {
                id: id.into(),
                extension: id.split('.').next().unwrap_or(id).into(),
                label: id.into(),
                extensions: vec![ext.into()],
                kind: ExtensionType::Component,
                text: true,
                text_style: TextStyle::Code,
                preview_mode: false,
                component: component.then(|| ComponentSpec {
                    module: "e.wasm".into(),
                    world: "margin:ext/blocks-editor@0.1.0".into(),
                    ..Default::default()
                }),
                ..Default::default()
            })
        };
        // A text editor with no module has no view. A blocks editor has one.
        let editors = vec![
            (4, text_editor("plain.editor", "zzz", false)),
            (7, text_editor("rich.editor", "yyy", true)),
        ];
        let registry = EditorRegistry::empty().with_extensions(&editors);
        let code = registry.resolve(Path::new("a.zzz"), None);
        assert_eq!(code.view, None);
        assert_eq!(code.claimed_by, Some(4));
        let rich = registry.resolve(Path::new("a.yyy"), None);
        assert_eq!(rich.view, Some(7));
        assert_eq!(rich.claimed_by, Some(7));
        // Plain text and a surface editor have no claiming text editor.
        assert_eq!(
            registry.resolve(Path::new("a.txt"), Some(b"x")).claimed_by,
            None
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
        let mut editors = code_editors();
        editors.extend([
            (10, editor("wordcraft.document", "rtf")),
            (11, editor("rtfpad.editor", "rtf")),
            (12, editor("mdpro.editor", "md")),
        ]);
        let registry = EditorRegistry::empty().with_extensions(&editors);
        let path = Path::new("letter.rtf");
        // Without a choice, the last one registered wins.
        assert_eq!(
            registry.resolve_preferred(path, None, None).map(|s| s.kind),
            Some(EditorKind::Extension(11))
        );
        assert_eq!(
            registry
                .resolve_preferred(path, None, Some("wordcraft.document"))
                .map(|s| s.kind),
            Some(EditorKind::Extension(10))
        );
        // A choice that does not open the type, or is gone, falls back to the default.
        assert_eq!(
            registry
                .resolve_preferred(path, None, Some("markdown"))
                .map(|s| s.kind),
            Some(EditorKind::Extension(11))
        );
        // A built-in can win back its type.
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.md"), Some(b"# Hi"), Some("markdown"))
                .map(|s| s.kind),
            Some(EditorKind::Text(TextKind::Prose("markdown")))
        );
        assert_eq!(
            registry
                .resolve_preferred(Path::new("a.md"), Some(b"# Hi"), None)
                .map(|s| s.kind),
            Some(EditorKind::Extension(12))
        );
    }

    #[test]
    fn invalid_utf8_is_not_text() {
        assert!(!is_text(&[0xc3, 0x28]));
        assert!(is_text("é".as_bytes()));
        // The first byte of "é" alone, as at the end of a file's first 8 KiB.
        assert!(is_text(&[b'a', 0xc3]));
    }

    fn media_registry() -> EditorRegistry {
        let editors = crate::extensions::fixture_editors(&["media"])
            .into_iter()
            .map(|e| (0, Arc::new(e)))
            .collect::<Vec<_>>();
        EditorRegistry::empty().with_extensions(&editors)
    }

    /// Without VectorCraft installed an `.svg` opens in the media preview, as it always did; a
    /// `.vectorcraft` file has no editor then. With its fixture loaded the drawing editor
    /// claims both types.
    #[test]
    fn an_svg_opens_in_the_media_preview_unless_vectorcraft_is_installed() {
        let registry = media_registry();
        assert_eq!(
            preview_kind(
                &registry,
                "logo.svg",
                Some(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
            ),
            Some(MediaKind::Image)
        );
        assert!(
            registry
                .default_editor_id(Path::new("a.vectorcraft"))
                .is_none()
        );
        let head: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        let load = |names: &[&str]| {
            let editors = crate::extensions::fixture_editors(names)
                .into_iter()
                .enumerate()
                .map(|(i, e)| (i, Arc::new(e)))
                .collect::<Vec<_>>();
            EditorRegistry::empty().with_extensions(&editors)
        };
        // VectorCraft alone: it opens both types, and an SVG's tab has a Preview beside Edit.
        let alone = load(&["vectorcraft"]);
        assert!(
            alone
                .default_editor_id(Path::new("a.vectorcraft"))
                .is_some()
        );
        let svg = alone.resolve(Path::new("logo.svg"), Some(head));
        assert_eq!(svg.kind, EditorKind::Extension(0));
        assert_eq!(svg.preview, Some(MediaKind::Image));
        let own = alone.resolve(Path::new("a.vectorcraft"), None);
        assert_eq!(own.kind, EditorKind::Extension(0));
        assert_eq!(own.preview, None);
        // Next to the media preview the SVG still opens in VectorCraft's tab, which starts in
        // Preview.
        let both = load(&["media", "vectorcraft"]);
        let svg = both.resolve(Path::new("logo.svg"), Some(head));
        assert!(
            matches!(svg.kind, EditorKind::Extension(_)),
            "{:?}",
            svg.kind
        );
        assert_eq!(svg.preview, Some(MediaKind::Image));
    }

    /// Without PhotoCraft, a PNG, JPEG, WebP or TIFF opens in the media preview and a `.psd`
    /// has no editor. With only its fixture loaded, the four image types resolve to it with a
    /// Preview and a `.psd` resolves to it with none. Next to the media preview the image types
    /// open in PhotoCraft's tab, which starts in Preview.
    #[test]
    fn images_open_in_the_media_preview_unless_photocraft_is_installed() {
        let registry = media_registry();
        let heads: [(&str, &[u8]); 4] = [
            ("a.png", b"\x89PNG\r\n\x1a\n"),
            ("a.jpg", b"\xff\xd8\xff\xe0"),
            ("a.webp", b"RIFF\0\0\0\0WEBP"),
            ("a.tif", b"II*\0"),
        ];
        for (name, head) in heads {
            assert_eq!(
                preview_kind(&registry, name, Some(head)),
                Some(MediaKind::Image),
                "{name}"
            );
        }
        assert!(registry.default_editor_id(Path::new("a.psd")).is_none());
        let load = |names: &[&str]| {
            let editors = crate::extensions::fixture_editors(names)
                .into_iter()
                .enumerate()
                .map(|(i, e)| (i, Arc::new(e)))
                .collect::<Vec<_>>();
            EditorRegistry::empty().with_extensions(&editors)
        };
        let alone = load(&["photocraft"]);
        for (name, head) in heads {
            let resolved = alone.resolve(Path::new(name), Some(head));
            assert_eq!(resolved.kind, EditorKind::Extension(0), "{name}");
            assert_eq!(resolved.preview, Some(MediaKind::Image), "{name}");
        }
        let psd = alone.resolve(Path::new("a.psd"), Some(b"8BPS"));
        assert_eq!(psd.kind, EditorKind::Extension(0));
        assert_eq!(psd.preview, None);
        let both = load(&["media", "photocraft"]);
        for (name, head) in heads {
            let resolved = both.resolve(Path::new(name), Some(head));
            assert!(
                matches!(resolved.kind, EditorKind::Extension(_)),
                "{name}: {:?}",
                resolved.kind
            );
            assert_eq!(resolved.preview, Some(MediaKind::Image), "{name}");
        }
    }

    fn preview_kind(
        registry: &EditorRegistry,
        name: &str,
        head: Option<&[u8]>,
    ) -> Option<MediaKind> {
        match registry.resolve_claimed(Path::new(name), head)?.kind {
            EditorKind::Preview(kind) => Some(kind),
            _ => None,
        }
    }

    /// The media types and heads of main's `media_kind` tests: each of today's 24 types, opened
    /// with valid first bytes, is in the preview as the media kind it had.
    #[test]
    fn every_media_type_with_valid_first_bytes_opens_in_the_preview() {
        use MediaKind::{Audio, Image, Video};
        let registry = media_registry();
        let mp4: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0";
        let cases: Vec<(&str, &[u8], MediaKind)> = vec![
            ("a.png", b"\x89PNG\r\n\x1a\n\0\0", Image),
            ("a.JPG", &[0xff, 0xd8, 0xff, 0xe0], Image),
            ("a.jpeg", &[0xff, 0xd8, 0xff, 0xe0], Image),
            ("a.gif", b"GIF89a\x01\0", Image),
            ("a.gif", b"GIF87a\x01\0", Image),
            ("a.webp", b"RIFF\0\0\0\0WEBPVP8 ", Image),
            ("a.bmp", b"BM\0\0", Image),
            ("a.tif", b"II*\0\0\0", Image),
            ("a.tiff", b"MM\0*\0\0", Image),
            ("a.ico", &[0, 0, 1, 0, 1, 0], Image),
            ("a.heic", b"\0\0\0\x20ftypheic\0\0\0\0", Image),
            ("a.heif", b"\0\0\0\x20ftypheic\0\0\0\0", Image),
            (
                "a.svg",
                b"<?xml version=\"1.0\"?>\n<!-- c -->\n<!DOCTYPE svg>\n<svg xmlns",
                Image,
            ),
            ("a.mp4", mp4, Video),
            ("a.m4v", mp4, Video),
            ("a.mov", mp4, Video),
            ("a.mov", b"\0\0\0\x08wide\0\0", Video),
            ("a.mov", b"\0\0\0\x08moov\0\0", Video),
            ("a.m4a", b"\0\0\0\x1cftypM4A ", Audio),
            ("a.mp3", b"ID3\x04\0", Audio),
            ("a.mp3", &[0xff, 0xfb, 0x90, 0x64], Audio),
            ("a.aac", &[0xff, 0xf1, 0x50, 0x80], Audio),
            ("a.wav", b"RIFF\0\0\0\0WAVEfmt ", Audio),
            ("a.aif", b"FORM\0\0\0\0AIFFCOMM", Audio),
            ("a.aiff", b"FORM\0\0\0\0AIFFCOMM", Audio),
            ("a.aifc", b"FORM\0\0\0\0AIFCCOMM", Audio),
            ("a.flac", b"fLaC\0", Audio),
            ("a.caf", b"caff\0\x01", Audio),
            ("a.webm", &[0x1a, 0x45, 0xdf, 0xa3], Video),
            ("a.ogv", b"OggS\0\x02", Video),
            ("a.ogg", b"OggS\0\x02", Audio),
            ("a.oga", b"OggS\0\x02", Audio),
            ("a.opus", b"OggS\0\x02", Audio),
        ];
        for (name, head, kind) in cases {
            assert_eq!(
                preview_kind(&registry, name, Some(head)),
                Some(kind),
                "{name}"
            );
            assert_eq!(
                registry.resolve(Path::new(name), Some(head)).id,
                "media.viewer"
            );
        }
        // The 29 types of the preview, and no more.
        let claims = registry.claims();
        let (_, extensions, kind) = claims.iter().find(|(id, ..)| id == "media.viewer").unwrap();
        assert!(matches!(kind, EditorKind::Preview(_)));
        assert_eq!(extensions.len(), 29);
    }

    /// A media extension with the wrong first bytes, or none known, is not the preview's.
    #[test]
    fn a_media_file_with_the_wrong_first_bytes_falls_through() {
        let registry = media_registry();
        let wrong: Vec<(&str, &[u8])> = vec![
            ("a.png", b"hello"),
            ("a.png", b""),
            ("photo.png", b"not a picture"),
            ("a.mp4", b"\x89PNG\r\n\x1a\n"),
            ("clip.mp4", &[0; 64]),
            ("a.svg", b"<html><svg"),
            ("a.mp3", &[0xff, 0xf1, 0x50, 0x80]),
            ("a.aac", &[0xff, 0xfb, 0x90, 0x64]),
            ("a.webm", b"OggS\0\x02"),
            ("a.ogg", &[0x1a, 0x45, 0xdf, 0xa3]),
        ];
        for (name, head) in wrong {
            assert_eq!(preview_kind(&registry, name, Some(head)), None, "{name}");
        }
        // Text falls to plain text, other bytes to no editor, as on main.
        assert_eq!(
            registry
                .resolve(Path::new("photo.png"), Some(b"not a picture"))
                .kind,
            EditorKind::Text(TextKind::Plain)
        );
        assert_eq!(
            registry.resolve(Path::new("clip.mp4"), Some(&[0; 64])).kind,
            EditorKind::Unsupported
        );
        // With no head known, a type with a magic rule does not match.
        assert_eq!(preview_kind(&registry, "a.png", None), None);
        // Another editor of the type still opens it when the bytes are not media.
        let other = Arc::new(FileEditor {
            id: "photocraft.editor".into(),
            extension: "photocraft".into(),
            label: "Photos".into(),
            extensions: vec!["png".into()],
            ..Default::default()
        });
        let mut editors: Vec<(usize, Arc<FileEditor>)> =
            crate::extensions::fixture_editors(&["media"])
                .into_iter()
                .map(|e| (0, Arc::new(e)))
                .collect();
        editors.push((1, other));
        let registry = EditorRegistry::empty().with_extensions(&editors);
        assert_eq!(
            registry.resolve(Path::new("a.png"), Some(b"hello")).kind,
            EditorKind::Extension(1)
        );
        // It wins over the preview whatever loaded first, and the preview is the person's choice.
        let png: &[u8] = b"\x89PNG\r\n\x1a\n";
        assert_eq!(
            registry.resolve(Path::new("a.png"), Some(png)).kind,
            EditorKind::Extension(1)
        );
        for saved in ["preview", "media.viewer"] {
            assert_eq!(
                registry
                    .resolve_preferred(Path::new("a.png"), Some(png), Some(saved))
                    .map(|s| s.kind),
                Some(EditorKind::Preview(MediaKind::Image)),
                "{saved}"
            );
            // A choice of the preview for bytes it does not show is the default's.
            assert_eq!(
                registry
                    .resolve_preferred(Path::new("a.png"), Some(b"hello"), Some(saved))
                    .map(|s| s.kind),
                Some(EditorKind::Extension(1))
            );
        }
    }

    #[test]
    fn with_no_media_extension_a_png_opens_no_preview() {
        let registry = registry();
        assert_eq!(
            registry
                .resolve(Path::new("a.png"), Some(b"\x89PNG\r\n\x1a\n\0"))
                .kind,
            EditorKind::Unsupported
        );
        assert_eq!(
            registry
                .resolve_preferred(
                    Path::new("a.png"),
                    Some(b"\x89PNG\r\n\x1a\n"),
                    Some("preview")
                )
                .map(|s| s.kind),
            None
        );
    }

    #[test]
    fn the_magic_matcher_takes_masks_and_offsets() {
        let bytes = |offset, hex: &[u8], mask: Option<&[u8]>| MagicTest::Bytes {
            offset,
            bytes: hex.to_vec(),
            mask: mask.map(<[u8]>::to_vec),
        };
        let rule = vec![
            vec![bytes(0, &[0xff], None), bytes(1, &[0xf0], Some(&[0xf6]))],
            vec![bytes(4, b"ftyp", None)],
        ];
        assert!(magic_matches(&rule, &[0xff, 0xf1, 0, 0]));
        assert!(magic_matches(&rule, &[0xff, 0xf9, 0, 0]));
        assert!(!magic_matches(&rule, &[0xff, 0xfb, 0, 0]));
        assert!(magic_matches(&rule, b"\0\0\0\x20ftyp"));
        // A head too short for a test fails it, and no rule passes everything.
        assert!(!magic_matches(&rule, b"\0\0\0\x20fty"));
        assert!(magic_matches(&[], b""));
    }

    /// The first bytes of a file of each type the media view shows, so its check passes.
    fn media_head(ext: &str) -> Vec<u8> {
        match ext {
            "png" => b"\x89PNG\r\n\x1a\n....".to_vec(),
            "jpg" | "jpeg" => vec![0xff, 0xd8, 0xff, 0xe0],
            "gif" => b"GIF89a".to_vec(),
            "webp" => b"RIFF....WEBP".to_vec(),
            "bmp" => b"BM......".to_vec(),
            "tif" | "tiff" => b"II*\0....".to_vec(),
            "ico" => vec![0, 0, 1, 0, 1, 0],
            "svg" => b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
            "heic" | "heif" | "mp4" | "m4v" | "mov" | "m4a" => b"....ftypisom".to_vec(),
            "mp3" => b"ID3\x04".to_vec(),
            "aac" => vec![0xff, 0xf1, 0x50, 0x80],
            "wav" => b"RIFF....WAVE".to_vec(),
            "aif" | "aiff" | "aifc" => b"FORM....AIFF".to_vec(),
            "flac" => b"fLaC".to_vec(),
            "caf" => b"caff".to_vec(),
            "webm" => vec![0x1a, 0x45, 0xdf, 0xa3],
            "ogv" | "ogg" | "oga" | "opus" => b"OggS".to_vec(),
            _ => b"text\n".to_vec(),
        }
    }

    /// Which editor opens `path` and in which view, as the registry picks them.
    fn route(path: &str, registry: &EditorRegistry, cx: &gpui::App) -> String {
        use crate::extensions::ExtensionHost;
        use crate::extensions::manifest::ExtensionType;
        let path = Path::new(path);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let head = media_head(&ext);
        let spec = registry.resolve(path, Some(&head));
        let view = match spec.kind {
            EditorKind::Text(kind) => {
                match spec.view.and_then(|index| ExtensionHost::editor(index, cx)) {
                    Some(editor) if editor.kind == ExtensionType::Web => "page".to_string(),
                    Some(editor) if editor.figure.is_some() => "figure".to_string(),
                    Some(_) => "blocks".to_string(),
                    None => match kind {
                        TextKind::Code(language) => format!("code {language}"),
                        TextKind::Prose(_) => "source".to_string(),
                        TextKind::Plain => "plain".to_string(),
                    },
                }
            }
            EditorKind::Preview(kind) => format!("preview {}", kind.label()),
            EditorKind::Extension(_) => "extension".to_string(),
            EditorKind::Install => "install".to_string(),
            EditorKind::Unsupported => "none".to_string(),
        };
        // Markdown, the HTML page and the media view had these ids before they moved into
        // their extensions.
        let id = match spec.id.as_ref() {
            "media.viewer" => "preview",
            "markdown.editor" => "markdown",
            "html.editor" => "html",
            other => other,
        };
        format!("{id} {view}")
    }

    /// For every selector of the four default extensions' fixtures, the editor that opens a
    /// file of the type and the view it opens in. The moves of the editors into their
    /// extensions may change how a result is described, never the result.
    #[gpui::test]
    fn the_default_extensions_types_open_in_the_editors_and_views_they_did(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| crate::extensions::init_fixtures(&crate::extensions::BUNDLED_FIXTURES, cx));
        let table: Vec<(String, String)> = cx.update(|cx| {
            let registry = EditorRegistry::empty()
                .with_extensions(&crate::extensions::ExtensionHost::editors(cx));
            let mut selectors: Vec<String> = Vec::new();
            for editor in crate::extensions::ExtensionHost::loaded_editors(cx) {
                for ext in &editor.extensions {
                    selectors.push(format!("*.{ext}"));
                }
                selectors.extend(editor.file_names.iter().cloned());
            }
            selectors
                .into_iter()
                .map(|selector| {
                    let name = selector
                        .strip_prefix("*.")
                        .map_or_else(|| selector.clone(), |ext| format!("file.{ext}"));
                    let routed = route(&name, &registry, cx);
                    (selector, routed)
                })
                .collect()
        });
        let routed: Vec<(&str, &str, &str)> = table
            .iter()
            .map(|(selector, routed)| {
                let (id, view) = routed.split_once(' ').unwrap_or((routed, ""));
                (selector.as_str(), id, view)
            })
            .collect();
        // Recorded on main, before the routing moved: selector, editor id, view.
        let expected: [(&str, &str, &str); 58] = [
            ("*.md", "markdown", "blocks"),
            ("*.markdown", "markdown", "blocks"),
            ("*.mmd", "markdown.mermaid", "figure"),
            ("*.mermaid", "markdown.mermaid", "figure"),
            ("*.html", "html", "page"),
            ("*.htm", "html", "page"),
            ("*.rs", "code.editor", "code rust"),
            ("*.toml", "code.editor", "code toml"),
            ("*.json", "code.editor", "code json"),
            ("*.jsonc", "code.editor", "code json"),
            ("*.js", "code.editor", "code javascript"),
            ("*.mjs", "code.editor", "code javascript"),
            ("*.cjs", "code.editor", "code javascript"),
            ("*.jsx", "code.editor", "code javascript"),
            ("*.ts", "code.editor", "code typescript"),
            ("*.mts", "code.editor", "code typescript"),
            ("*.cts", "code.editor", "code typescript"),
            ("*.tsx", "code.editor", "code tsx"),
            ("*.py", "code.editor", "code python"),
            ("*.pyi", "code.editor", "code python"),
            ("*.css", "code.editor", "code css"),
            ("*.sh", "code.editor", "code bash"),
            ("*.bash", "code.editor", "code bash"),
            ("*.zsh", "code.editor", "code bash"),
            ("Cargo.lock", "code.editor", "code toml"),
            (".bashrc", "code.editor", "code bash"),
            (".zshrc", "code.editor", "code bash"),
            (".profile", "code.editor", "code bash"),
            (".bash_profile", "code.editor", "code bash"),
            ("*.png", "preview", "preview image"),
            ("*.jpg", "preview", "preview image"),
            ("*.jpeg", "preview", "preview image"),
            ("*.gif", "preview", "preview image"),
            ("*.webp", "preview", "preview image"),
            ("*.bmp", "preview", "preview image"),
            ("*.tif", "preview", "preview image"),
            ("*.tiff", "preview", "preview image"),
            ("*.ico", "preview", "preview image"),
            ("*.svg", "preview", "preview image"),
            ("*.heic", "preview", "preview image"),
            ("*.heif", "preview", "preview image"),
            ("*.mp4", "preview", "preview video"),
            ("*.m4v", "preview", "preview video"),
            ("*.mov", "preview", "preview video"),
            ("*.m4a", "preview", "preview audio"),
            ("*.mp3", "preview", "preview audio"),
            ("*.aac", "preview", "preview audio"),
            ("*.wav", "preview", "preview audio"),
            ("*.aif", "preview", "preview audio"),
            ("*.aiff", "preview", "preview audio"),
            ("*.aifc", "preview", "preview audio"),
            ("*.flac", "preview", "preview audio"),
            ("*.caf", "preview", "preview audio"),
            ("*.webm", "preview", "preview video"),
            ("*.ogv", "preview", "preview video"),
            ("*.ogg", "preview", "preview audio"),
            ("*.oga", "preview", "preview audio"),
            ("*.opus", "preview", "preview audio"),
        ];
        assert_eq!(routed, expected);
    }
}
