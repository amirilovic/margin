//! What the core shows for a file type: the badge on a tab, the chip on the start screen, and
//! the drop area's sample badges and sentence.
//!
//! Extensions declare these in `contributes.fileTypes` (`designs/EXTENSIONS.md`, "Manifest"), and
//! a catalog entry carries the same list for an extension that is not installed. The table
//! built here has one slot per file extension or file name. A loaded extension beats a catalog
//! entry, which beats the core's own plain-text types, and among loaded extensions the one
//! loaded later wins. [`crate::extensions::ExtensionHost::file_types`] keeps the table and
//! builds it again when the host's generation changes, so a lookup is one hash map read.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use gpui::SharedString;
use serde::Deserialize;

use crate::editors::{MagicTest, MediaKind};
use crate::extensions::catalog::CatalogEntry;
use crate::extensions::manifest::FileEditor;

/// The badge of a type nothing declares.
pub const NEUTRAL_LETTER: &str = "F";
pub const NEUTRAL_COLOR: u32 = 0x6e7781;
/// The chip of a type no category claims, which sorts after every other chip.
pub const OTHER_LABEL: &str = "Other";
pub const OTHER_ORDER: i32 = i32::MAX;

/// A type's badge as an extension declares it: one or two characters on a colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub letter: SharedString,
    /// `0xrrggbb`.
    pub color: u32,
}

impl Badge {
    fn neutral() -> Self {
        Self {
            letter: NEUTRAL_LETTER.into(),
            color: NEUTRAL_COLOR,
        }
    }
}

/// A start screen chip: its label, and its place among the chips (lower first, ties by label).
#[derive(Clone, Debug)]
pub struct FileGroup {
    pub order: i32,
    pub label: SharedString,
}

impl FileGroup {
    pub fn new(label: impl Into<SharedString>, order: i32) -> Self {
        Self {
            order,
            label: label.into(),
        }
    }

    /// The chip of a type no category claims.
    pub fn other() -> Self {
        Self::new(OTHER_LABEL, OTHER_ORDER)
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

// Two chips are the same chip when they have the same label and the same place.
impl PartialEq for FileGroup {
    fn eq(&self, other: &Self) -> bool {
        self.order == other.order && self.label == other.label
    }
}

impl Eq for FileGroup {}

impl std::hash::Hash for FileGroup {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.order.hash(state);
        self.label.hash(state);
    }
}

impl PartialOrd for FileGroup {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FileGroup {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order
            .cmp(&other.order)
            .then_with(|| self.label.as_ref().cmp(other.label.as_ref()))
    }
}

/// `contributes.fileTypes[]` as it is written, in a manifest or in a catalog entry.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawFileType {
    #[serde(default)]
    selector: Vec<String>,
    #[serde(default)]
    badge: Option<RawBadge>,
    #[serde(default)]
    category: Option<RawCategory>,
    #[serde(default)]
    media: Option<String>,
    #[serde(default)]
    magic: Option<Vec<Vec<RawMagicTest>>>,
    #[serde(default)]
    no_editor_detail: Option<String>,
}

/// One test of a `magic` alternative as it is written.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMagicTest {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    hex: Option<String>,
    #[serde(default)]
    mask: Option<String>,
    #[serde(default)]
    xml_root: Option<String>,
}

impl RawMagicTest {
    fn parse(&self) -> Option<MagicTest> {
        if let Some(root) = self.xml_root.as_deref().filter(|r| !r.is_empty()) {
            return Some(MagicTest::XmlRoot(root.to_string()));
        }
        let bytes = parse_hex(self.hex.as_deref()?)?;
        let mask = match self.mask.as_deref() {
            Some(mask) => Some(parse_hex(mask).filter(|m| m.len() == bytes.len())?),
            None => None,
        };
        Some(MagicTest::Bytes {
            offset: self.offset,
            bytes,
            mask,
        })
    }
}

/// `"89504e47"` as bytes. Empty text and an odd number of digits are not hex.
fn parse_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[derive(Deserialize)]
struct RawBadge {
    #[serde(default)]
    letter: String,
    #[serde(default)]
    color: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCategory {
    #[serde(default)]
    label: String,
    #[serde(default)]
    order: i32,
    #[serde(default)]
    in_sentence: Option<String>,
}

/// A category a type belongs to: the start screen chip, and the word the drop area uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryDecl {
    pub label: String,
    pub order: i32,
    /// How the drop area's sentence says the category, when its label does not fit there.
    pub in_sentence: Option<String>,
}

/// One entry of `fileTypes`, checked. A badge or a category that is not valid was logged and
/// left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "RawFileType")]
pub struct FileTypeDecl {
    /// File extensions, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// Exact file names.
    pub file_names: Vec<String>,
    pub badge: Option<(String, u32)>,
    pub category: Option<CategoryDecl>,
    /// What the media view shows the type as. Without it the type is not shown there.
    pub media: Option<MediaKind>,
    /// What the first bytes of a file of the type must look like: a list of alternatives, each a
    /// list of tests that must all pass. Empty means no check.
    pub magic: Vec<Vec<MagicTest>>,
    /// The line the no-editor card shows for the type. When it is set, the card also offers
    /// "Open with default app".
    pub no_editor_detail: Option<String>,
}

impl From<RawFileType> for FileTypeDecl {
    fn from(raw: RawFileType) -> Self {
        let (mut extensions, mut file_names) = (Vec::new(), Vec::new());
        for selector in &raw.selector {
            match selector.strip_prefix("*.") {
                Some(ext) if !ext.contains(['*', '/']) => extensions.push(ext.to_ascii_lowercase()),
                Some(_) => log::warn!("fileTypes selector {selector} is not supported"),
                None => file_names.push(selector.clone()),
            }
        }
        let badge = raw.badge.and_then(|b| {
            let letters = b.letter.chars().count();
            if !(1..=2).contains(&letters) {
                log::warn!(
                    "fileTypes {:?}: the badge letter {:?} is not one or two characters; badge left out",
                    raw.selector,
                    b.letter
                );
                return None;
            }
            match parse_color(&b.color) {
                Some(color) => Some((b.letter, color)),
                None => {
                    log::warn!(
                        "fileTypes {:?}: the badge colour {:?} is not #rrggbb; badge left out",
                        raw.selector,
                        b.color
                    );
                    None
                }
            }
        });
        let category = raw.category.and_then(|c| {
            if c.label.trim().is_empty() {
                log::warn!(
                    "fileTypes {:?}: the category has no label; category left out",
                    raw.selector
                );
                return None;
            }
            Some(CategoryDecl {
                label: c.label,
                order: c.order,
                in_sentence: c.in_sentence.filter(|s| !s.trim().is_empty()),
            })
        });
        let mut magic = Vec::new();
        for alternative in raw.magic.iter().flatten() {
            let tests: Option<Vec<MagicTest>> = alternative.iter().map(|t| t.parse()).collect();
            match tests {
                Some(tests) if !tests.is_empty() => magic.push(tests),
                _ => log::warn!(
                    "fileTypes {:?}: a magic alternative is not valid; alternative left out",
                    raw.selector
                ),
            }
        }
        let mut media = raw.media.as_deref().and_then(|text| {
            let kind = MediaKind::parse(text);
            if kind.is_none() {
                log::warn!(
                    "fileTypes {:?}: media {text:?} is not image, video or audio; left out",
                    raw.selector
                );
            }
            kind
        });
        // A rule with no valid alternative would let every file through.
        if raw.magic.as_ref().is_some_and(|m| !m.is_empty()) && magic.is_empty() {
            log::warn!(
                "fileTypes {:?}: no magic alternative is valid; the type is not shown in the preview",
                raw.selector
            );
            media = None;
        }
        Self {
            extensions,
            file_names,
            badge,
            category,
            media,
            magic,
            no_editor_detail: raw.no_editor_detail.filter(|d| !d.trim().is_empty()),
        }
    }
}

/// `#rrggbb` as `0xrrggbb`.
fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

#[derive(Clone, Debug, Default)]
struct Slot {
    badge: Option<Badge>,
    category: Option<(FileGroup, Option<SharedString>)>,
    no_editor_detail: Option<SharedString>,
}

impl Slot {
    fn apply(&mut self, decl: &FileTypeDecl) {
        if let Some((letter, color)) = &decl.badge {
            self.badge = Some(Badge {
                letter: letter.clone().into(),
                color: *color,
            });
        }
        if let Some(detail) = &decl.no_editor_detail {
            self.no_editor_detail = Some(detail.clone().into());
        }
        if let Some(category) = &decl.category {
            self.category = Some((
                FileGroup::new(category.label.clone(), category.order),
                category.in_sentence.clone().map(Into::into),
            ));
        }
    }
}

/// One category the drop area names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SentenceCategory {
    group: FileGroup,
    /// What the sentence says: the category's `inSentence`, else its label.
    word: SharedString,
    /// The badge of the first type the category opens.
    badge: Badge,
}

/// What the start screen's drop area shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropArea {
    /// The first four categories' badges.
    pub badges: Vec<Badge>,
    /// For example "documents, code, images, video and audio".
    pub types: String,
}

/// The badge and chip of every file type Margin knows, by file extension and by file name.
#[derive(Debug, Default)]
pub struct FileTypes {
    by_extension: HashMap<String, Slot>,
    by_name: HashMap<String, Slot>,
    sentence: Vec<SentenceCategory>,
}

/// The types the core itself shows: plain text.
fn core_declarations() -> Vec<FileTypeDecl> {
    let text = || CategoryDecl {
        label: "Text".into(),
        order: 20,
        in_sentence: None,
    };
    vec![
        FileTypeDecl {
            extensions: vec!["txt".into(), "text".into()],
            badge: Some(("T".into(), NEUTRAL_COLOR)),
            category: Some(text()),
            ..FileTypeDecl::default()
        },
        // A log file is text, with the neutral badge.
        FileTypeDecl {
            extensions: vec!["log".into()],
            category: Some(text()),
            ..FileTypeDecl::default()
        },
    ]
}

impl FileTypes {
    /// The table of the core's own types alone: what Margin shows with no extension loaded.
    pub fn core() -> Arc<Self> {
        static CORE: OnceLock<Arc<FileTypes>> = OnceLock::new();
        CORE.get_or_init(|| Arc::new(Self::build(&[], &[]))).clone()
    }

    /// The table for `editors` (lowest priority first, so the last one wins) and the catalog
    /// entries that are not installed, which come under the loaded ones and over the core.
    pub fn build(editors: &[Arc<FileEditor>], not_installed: &[CatalogEntry]) -> Self {
        let mut table = Self::default();
        for decl in core_declarations() {
            table.apply(&decl);
        }
        for entry in not_installed {
            for decl in &entry.file_types {
                table.apply(decl);
            }
        }
        for editor in editors {
            for decl in &editor.file_types {
                table.apply(decl);
            }
        }
        table.sentence = table.sentence_categories(editors);
        table
    }

    fn apply(&mut self, decl: &FileTypeDecl) {
        for ext in &decl.extensions {
            self.by_extension
                .entry(ext.clone())
                .or_default()
                .apply(decl);
        }
        for name in &decl.file_names {
            self.by_name.entry(name.clone()).or_default().apply(decl);
        }
    }

    /// The categories of the types the default extensions open, in chip order, each with the
    /// badge of the first type it opens.
    fn sentence_categories(&self, editors: &[Arc<FileEditor>]) -> Vec<SentenceCategory> {
        let mut found: Vec<SentenceCategory> = Vec::new();
        for editor in editors.iter().filter(|e| e.bundled) {
            for ext in &editor.extensions {
                let Some(slot) = self.by_extension.get(ext) else {
                    continue;
                };
                let Some((group, word)) = &slot.category else {
                    continue;
                };
                if found.iter().any(|c| c.group == *group) {
                    continue;
                }
                found.push(SentenceCategory {
                    group: group.clone(),
                    word: word.clone().unwrap_or_else(|| group.label.clone()),
                    badge: slot.badge.clone().unwrap_or_else(Badge::neutral),
                });
            }
        }
        found.sort_by(|a, b| a.group.cmp(&b.group));
        found
    }

    /// Every file extension the table knows, lowercase without the dot, sorted.
    pub fn extensions(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.by_extension.keys().map(String::as_str).collect();
        all.sort_unstable();
        all
    }

    fn slot(&self, path: &Path) -> Option<&Slot> {
        if let Some(slot) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|name| self.by_name.get(name))
        {
            return Some(slot);
        }
        let extension = path.extension().and_then(|e| e.to_str())?;
        match self.by_extension.get(extension) {
            Some(slot) => Some(slot),
            None if extension.bytes().any(|b| b.is_ascii_uppercase()) => {
                self.by_extension.get(&extension.to_ascii_lowercase())
            }
            None => None,
        }
    }

    /// The badge for `path`, the neutral one when no extension declares its type.
    pub fn badge(&self, path: &Path) -> Badge {
        self.slot(path)
            .and_then(|s| s.badge.clone())
            .unwrap_or_else(Badge::neutral)
    }

    /// The line the no-editor card shows for `path`, when its type declares one. Such a type
    /// also gets "Open with default app" on the card.
    pub fn no_editor_detail(&self, path: &Path) -> Option<SharedString> {
        self.slot(path).and_then(|s| s.no_editor_detail.clone())
    }

    /// The line of the card for a file the preview could not play: the one the types that
    /// macOS cannot play declare.
    pub fn playback_failed_detail(&self) -> Option<SharedString> {
        let mut details: Vec<&SharedString> = self
            .by_extension
            .values()
            .filter_map(|s| s.no_editor_detail.as_ref())
            .collect();
        details.sort();
        details.first().map(|d| (*d).clone())
    }

    /// The start screen chip `path` is under, "Other" when no category claims its type.
    pub fn group(&self, path: &Path) -> FileGroup {
        self.slot(path)
            .and_then(|s| s.category.as_ref().map(|(g, _)| g.clone()))
            .unwrap_or_else(FileGroup::other)
    }

    /// The drop area's sample badges and the sentence's list of types.
    pub fn drop_area(&self) -> DropArea {
        let words: Vec<String> = self
            .sentence
            .iter()
            .enumerate()
            .map(|(ix, c)| {
                // The first word starts the sentence, so it keeps the label's capital.
                if ix == 0 {
                    c.group.label.to_string()
                } else {
                    c.word.to_string()
                }
            })
            .collect();
        DropArea {
            badges: self
                .sentence
                .iter()
                .take(4)
                .map(|c| c.badge.clone())
                .collect(),
            types: words.join(", "),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::extensions::catalog::Catalog;
    use crate::extensions::{ExtensionHost, fixture_editors, init_fixtures};
    use gpui::TestAppContext;

    /// The four default extensions and the surface ones: every extension that declared a
    /// type of the old `icons.rs` and `start.rs` tables.
    const ALL: [&str; 12] = [
        "markdown",
        "html",
        "code",
        "media",
        "figcraft",
        "wordcraft",
        "gridcraft",
        "deckcraft",
        "pdfcraft",
        "vectorcraft",
        "photocraft",
        "filmcraft",
    ];

    /// `icons::badge_for` of main, as it was: file extensions with the letter and colour.
    const OLD_BADGES: &[(&[&str], &str, u32)] = &[
        (&["md", "markdown"], "M", 0x6e7781),
        (&["txt", "text"], "T", 0x6e7781),
        (&["figcraft", "fig", "jam"], "F", 0x7b5cd6),
        (&["html", "htm"], "H", 0xd4642a),
        (&["css"], "C", 0x5a6fd6),
        (&["rs"], "R", 0xb7410e),
        (&["toml"], "T", 0x8a7a12),
        (&["json", "jsonc"], "J", 0x8a7a12),
        (&["js", "mjs", "cjs", "jsx"], "J", 0xb59a00),
        (&["ts", "mts", "cts", "tsx"], "T", 0x2f6fde),
        (&["py", "pyi"], "P", 0x3572a5),
        (&["sh", "bash", "zsh"], "$", 0x3b3b3b),
        (&["xlsx", "xls", "csv"], "X", 0x1d7f45),
        (&["docx", "doc"], "W", 0x2b63c6),
        (&["pptx", "ppt"], "P", 0xc4532a),
        (&["pdf"], "P", 0xd0342c),
        (
            &[
                "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "heic", "heif",
            ],
            "I",
            0x8a5cd0,
        ),
        (&["mp4", "mov", "m4v", "webm", "mkv", "avi"], "V", 0xc4532a),
        (
            &[
                "mp3", "m4a", "aac", "wav", "aif", "aiff", "aifc", "flac", "caf", "ogg", "opus",
            ],
            "A",
            0xd4467d,
        ),
        (&["svg"], "S", 0xd4467d),
    ];

    /// `FileGroup::of` of main, as it was, with the chip's label and its place in the chip order.
    const OLD_GROUPS: &[(&[&str], &str)] = &[
        (&["md", "markdown"], "Markdown"),
        (&["txt", "text", "log"], "Text"),
        (&["html", "htm"], "HTML"),
        (
            &[
                "rs", "toml", "json", "jsonc", "js", "mjs", "cjs", "jsx", "ts", "mts", "cts",
                "tsx", "py", "pyi", "sh", "bash", "zsh", "css", "yaml", "yml", "c", "h", "cpp",
                "hpp", "go", "java", "rb", "swift", "kt", "sql", "xml",
            ],
            "Code",
        ),
        (&["docx", "doc", "odt", "rtf", "pages"], "Documents"),
        (&["xlsx", "xls", "csv", "ods", "numbers"], "Spreadsheets"),
        (&["pptx", "ppt", "odp", "key"], "Presentations"),
        (&["pdf"], "PDF"),
        (
            &[
                "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "heic", "heif",
                "svg",
            ],
            "Images",
        ),
        (
            &[
                "mp4", "mov", "m4v", "webm", "mkv", "avi", "mp3", "m4a", "aac", "wav", "aif",
                "aiff", "aifc", "flac", "caf", "ogg", "opus",
            ],
            "Video and audio",
        ),
        (&["figcraft", "fig", "jam"], "Boards"),
    ];

    /// The old `FileGroup` variants in their order.
    const OLD_CHIP_ORDER: [&str; 12] = [
        "Markdown",
        "Text",
        "Code",
        "HTML",
        "Documents",
        "Spreadsheets",
        "Presentations",
        "PDF",
        "Images",
        "Video and audio",
        "Boards",
        "Other",
    ];

    fn table_of(names: &[&str]) -> FileTypes {
        let editors: Vec<Arc<FileEditor>> =
            fixture_editors(names).into_iter().map(Arc::new).collect();
        FileTypes::build(&editors, &[])
    }

    fn badge_of(table: &FileTypes, ext: &str) -> (String, u32) {
        let b = table.badge(Path::new(&format!("x.{ext}")));
        (b.letter.to_string(), b.color)
    }

    fn label_of(table: &FileTypes, ext: &str) -> String {
        table
            .group(Path::new(&format!("x.{ext}")))
            .label
            .to_string()
    }

    #[test]
    fn the_extensions_declare_every_badge_and_chip_the_core_used_to_hold() {
        let table = table_of(&ALL);
        for (exts, letter, color) in OLD_BADGES {
            for ext in *exts {
                assert_eq!(
                    badge_of(&table, ext),
                    (letter.to_string(), *color),
                    "badge of .{ext}"
                );
                // The upper case spelling is the same type.
                assert_eq!(
                    badge_of(&table, &ext.to_uppercase()),
                    (letter.to_string(), *color)
                );
            }
        }
        for (exts, label) in OLD_GROUPS {
            for ext in *exts {
                assert_eq!(label_of(&table, ext), *label, "chip of .{ext}");
            }
        }
        // Types the old tables knew no badge for have the neutral one, whatever their chip.
        for ext in [
            "log", "yaml", "odt", "pages", "numbers", "key", "zzz", "docm",
        ] {
            assert_eq!(
                badge_of(&table, ext),
                ("F".to_string(), 0x6e7781),
                "badge of .{ext}"
            );
        }
        for ext in ["zzz", "docm", "wmv", "blend"] {
            assert_eq!(label_of(&table, ext), "Other", "chip of .{ext}");
        }
        // The one change: no extension in this repository opens .blend, so it is neutral.
        assert_eq!(badge_of(&table, "blend"), ("F".to_string(), 0x6e7781));
        // A path with no extension.
        assert_eq!(table.badge(Path::new("Makefile")), Badge::neutral());
        assert_eq!(table.group(Path::new("Makefile")), FileGroup::other());
    }

    #[test]
    fn chips_sort_as_the_old_enum_did() {
        let table = table_of(&ALL);
        let mut groups: Vec<FileGroup> = OLD_GROUPS
            .iter()
            .flat_map(|(exts, _)| exts.first())
            .map(|ext| table.group(Path::new(&format!("x.{ext}"))))
            .chain([table.group(Path::new("x.zzz"))])
            .collect();
        groups.reverse();
        groups.sort();
        let labels: Vec<&str> = groups.iter().map(FileGroup::label).collect();
        assert_eq!(labels, OLD_CHIP_ORDER);
    }

    #[test]
    fn the_drop_area_names_the_default_extensions_whatever_else_is_loaded() {
        for names in [&ALL[..4], &ALL[..]] {
            let area = table_of(names).drop_area();
            let badges: Vec<(String, u32)> = area
                .badges
                .iter()
                .map(|b| (b.letter.to_string(), b.color))
                .collect();
            assert_eq!(
                badges,
                [
                    ("M".to_string(), 0x6e7781),
                    ("R".to_string(), 0xb7410e),
                    ("H".to_string(), 0xd4642a),
                    ("D".to_string(), 0xc2477f),
                ]
            );
            assert_eq!(
                area.types,
                "Markdown, code, HTML, diagrams, images, video and audio"
            );
        }
        // With no default extension there is nothing to list.
        let area = table_of(&["figcraft"]).drop_area();
        assert!(area.badges.is_empty() && area.types.is_empty());
    }

    #[test]
    fn with_no_extension_loaded_text_keeps_its_badge_and_chip() {
        let table = FileTypes::build(&[], &[]);
        assert_eq!(badge_of(&table, "txt"), ("T".to_string(), 0x6e7781));
        assert_eq!(label_of(&table, "txt"), "Text");
        assert_eq!(label_of(&table, "log"), "Text");
        assert_eq!(badge_of(&table, "log"), ("F".to_string(), 0x6e7781));
        assert_eq!(badge_of(&table, "md"), ("F".to_string(), 0x6e7781));
        assert_eq!(label_of(&table, "md"), "Other");
    }

    #[gpui::test]
    fn a_made_up_format_gets_the_badge_and_chip_its_manifest_declares(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&["zine", "webdoc"], cx));
        let table = cx.update(|cx| ExtensionHost::file_types(cx));
        assert_eq!(badge_of(&table, "zine"), ("Z".to_string(), 0x2a9d8f));
        assert_eq!(
            table.group(Path::new("a.zine")),
            FileGroup::new("Zines", 120)
        );
        assert_eq!(badge_of(&table, "webdoc"), ("Wd".to_string(), 0xe76f51));
        assert_eq!(
            table.group(Path::new("a.WEBDOC")),
            FileGroup::new("Web docs", 130)
        );
        // Declared by an extension that is not a default one, so not in the drop area.
        assert!(table.drop_area().types.is_empty());
    }

    fn catalog(json: serde_json::Value) -> Catalog {
        serde_json::from_value(json).unwrap()
    }

    #[gpui::test]
    fn a_catalog_entry_not_installed_supplies_the_badge_and_chip(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let entries = catalog(serde_json::json!({"extensions": [
            {"id": "orbit", "name": "Orbit", "version": "1.0.0",
             "selector": ["*.orbit", "*.orb"],
             "fileTypes": [{"selector": ["*.orbit", "*.orb"],
                "badge": {"letter": "O", "color": "#112233"},
                "category": {"label": "Orbits", "order": 115}}]},
            // An older catalog entry: no fileTypes.
            {"id": "relic", "name": "Relic", "version": "1.0.0", "selector": ["*.relic"]},
        ]}));
        cx.update(|cx| {
            init_fixtures(&["markdown"], cx);
            ExtensionHost::set_catalog_for_tests(entries, dir.path().to_path_buf(), cx);
        });
        let table = cx.update(|cx| ExtensionHost::file_types(cx));
        assert_eq!(badge_of(&table, "orbit"), ("O".to_string(), 0x112233));
        assert_eq!(badge_of(&table, "orb"), ("O".to_string(), 0x112233));
        assert_eq!(
            table.group(Path::new("a.orbit")),
            FileGroup::new("Orbits", 115)
        );
        // The older entry gives the neutral badge and the Other chip, and nothing fails.
        assert_eq!(badge_of(&table, "relic"), ("F".to_string(), 0x6e7781));
        assert_eq!(label_of(&table, "relic"), "Other");
        // A loaded extension beats a catalog entry that is not installed, for the same type.
        let installed = catalog(serde_json::json!({"extensions": [
            {"id": "ghost", "name": "Ghost", "version": "1.0.0", "selector": ["*.md"],
             "fileTypes": [{"selector": ["*.md"], "badge": {"letter": "G", "color": "#ffffff"},
                "category": {"label": "Ghosts", "order": 1}}]}]}));
        cx.update(|cx| {
            ExtensionHost::set_catalog_for_tests(installed, dir.path().to_path_buf(), cx)
        });
        let table = cx.update(|cx| ExtensionHost::file_types(cx));
        assert_eq!(badge_of(&table, "md"), ("M".to_string(), 0x6e7781));
        assert_eq!(label_of(&table, "md"), "Markdown");
        // The orbit entry is gone with the old catalog.
        assert_eq!(badge_of(&table, "orbit"), ("F".to_string(), 0x6e7781));
    }

    #[gpui::test]
    fn the_table_is_built_again_only_when_the_generation_changes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // With no host at all, the core's own table.
        let core = cx.update(|cx| ExtensionHost::file_types(cx));
        assert!(Arc::ptr_eq(&core, &FileTypes::core()));
        cx.update(|cx| init_fixtures(&["markdown"], cx));
        let (a, b) = cx.update(|cx| (ExtensionHost::file_types(cx), ExtensionHost::file_types(cx)));
        assert!(Arc::ptr_eq(&a, &b));
        cx.update(|cx| {
            ExtensionHost::set_catalog_for_tests(Catalog::default(), dir.path().to_path_buf(), cx)
        });
        let c = cx.update(|cx| ExtensionHost::file_types(cx));
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn a_bad_badge_is_left_out_and_the_rest_of_the_entry_stays() {
        let decl: FileTypeDecl = serde_json::from_value(serde_json::json!({
            "selector": ["*.aaa", "Makefile", "*.b*"],
            "badge": {"letter": "Abc", "color": "#112233"},
            "category": {"label": "Things", "order": 5}
        }))
        .unwrap();
        assert_eq!(decl.extensions, ["aaa"]);
        assert_eq!(decl.file_names, ["Makefile"]);
        assert_eq!(decl.badge, None);
        assert_eq!(decl.category.as_ref().map(|c| c.order), Some(5));
        for color in ["112233", "#12345", "#gg0000", "red", "#1122334"] {
            let decl: FileTypeDecl = serde_json::from_value(serde_json::json!({
                "selector": ["*.x"], "badge": {"letter": "X", "color": color}
            }))
            .unwrap();
            assert_eq!(decl.badge, None, "{color}");
        }
        let decl: FileTypeDecl = serde_json::from_value(serde_json::json!({
            "selector": ["*.x"], "badge": {"letter": "Xy", "color": "#AbCdEf"}
        }))
        .unwrap();
        assert_eq!(decl.badge, Some(("Xy".to_string(), 0xabcdef)));
        // A file name selector works as the editors' selectors do.
        let table = FileTypes::build(&[], &[]);
        assert_eq!(table.group(Path::new("/w/Makefile")), FileGroup::other());
    }
}
