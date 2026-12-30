//! Extension manifests (`margin-extension.json`, `designs/PROTOCOL.md`) from the development
//! extensions folder. There is no install step or catalog yet: Margin reads every folder in
//! `MARGIN_EXTENSIONS_DIR` that has a manifest.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::file_types::FileTypeDecl;

/// The environment variable that names the development extensions folder.
pub const EXTENSIONS_DIR_ENV: &str = "MARGIN_EXTENSIONS_DIR";

/// The manifest's name inside an extension's folder.
// core-names: allow the core's own data file names
pub const MANIFEST: &str = "margin-extension.json";
// core-names: end

/// The executable key for this system.
#[cfg(target_os = "macos")]
pub const PLATFORM: &str = "macos-arm64";
#[cfg(windows)]
pub const PLATFORM: &str = "windows-x64";
#[cfg(target_os = "linux")]
pub const PLATFORM: &str = "linux-x64";

/// The platform key of an archive that is the same on every platform: component and web
/// extensions (`designs/EXTENSIONS.md`, "Catalog entry").
pub const ANY_PLATFORM: &str = "any";

/// The generations of the host contract Margin speaks: 1 is the surface protocol, 2 adds the
/// component and web runtimes.
pub const MARGIN_API: std::ops::RangeInclusive<u32> = 1..=2;

/// What runs an extension's editors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionType {
    /// WebAssembly in Margin, through a versioned interface. Margin draws.
    Component,
    /// A page in the system web view.
    Web,
    /// Its own process, drawing into a shared surface. A manifest without a type is this.
    #[default]
    Surface,
}

impl ExtensionType {
    /// The `marginApi` an extension of this type needs.
    pub fn margin_api(self) -> u32 {
        match self {
            Self::Surface => 1,
            Self::Component | Self::Web => 2,
        }
    }
}

/// How the core's text editor lays out the source of a text format (`textStyle` in the
/// manifest). Code is the only style. Extensions made for an older Margin may still say
/// `"prose"`, which loads and shows as code too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextStyle {
    /// Line numbers, no soft wrap, indent guides, the code text size.
    #[default]
    #[serde(alias = "prose")]
    Code,
}

/// The WebAssembly module of a component extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentSpec {
    /// The module, inside the extension's folder.
    pub module: PathBuf,
    /// The interface world it implements, for example `margin:ext/blocks-editor@0.1.0`.
    pub world: String,
    /// Extra modules the core loads on demand, by name.
    pub modules: Vec<(String, ModuleSpec)>,
    /// The memory the guest asks for, in MB. The core clamps it.
    pub memory_mb: Option<u32>,
    /// Typed characters that start an undo step of their own, for an editor that rewrites what
    /// they close (`component.breaks`).
    pub breaks: String,
}

/// An extra module of a component extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSpec {
    pub module: PathBuf,
    pub world: String,
}

/// The exporter module of a component or web extension: the WebAssembly component that turns
/// the core's text into a file (`exporter` in the manifest).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExporterSpec {
    /// The module, inside the extension's folder.
    pub module: PathBuf,
    /// The interface world it implements, for example `margin:ext/exporter@0.1.0`.
    pub world: String,
    /// The memory an export may use, in MB. The core clamps it.
    pub memory_mb: Option<u32>,
}

/// The page of a web extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebSpec {
    /// The entry page, inside the extension's folder.
    pub entry: String,
    /// A script run at the start of every frame the page shows, in a content world the frame's
    /// own scripts cannot see. It posts to Margin with `__marginPost`.
    pub inspector: Option<String>,
}

/// A language an extension contributes: a tree-sitter grammar compiled to WebAssembly, with
/// its queries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Language {
    pub id: String,
    pub label: String,
    /// File extensions it covers, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// Exact file names it covers.
    pub file_names: Vec<String>,
    pub grammar: Option<PathBuf>,
    pub highlights: Option<PathBuf>,
    pub injections: Option<PathBuf>,
    pub locals: Option<PathBuf>,
    /// The ids of languages this one may contain, such as `css` in a page language, which the highlighter
    /// parses inside the injections.
    pub injects: Vec<String>,
    /// Other names a fenced code block may use for the language, lowercase, such as `shell`
    /// for `bash`. The file extensions in `extensions` also name it.
    pub aliases: Vec<String>,
}

/// One file editor an extension contributes, ready to start.
#[derive(Clone, Debug, Default)]
pub struct FileEditor {
    /// `<extension id>.<editor id>`, for logs and the session file.
    pub id: String,
    pub extension: String,
    /// What the person sees, for example "Boards".
    pub label: String,
    /// File extensions this editor opens, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// Exact file names it opens.
    pub file_names: Vec<String>,
    /// File extensions it can write, lowercase. Empty means every type it opens. A file of
    /// another type is saved as `<name>.<first of these>` next to it.
    pub writes: Vec<String>,
    /// A surface editor opens the files it does not write by path (`opensPath`): `init` carries
    /// no bytes, and the core never reads such a file. See [`FileEditor::opens_by_path`].
    pub opens_path: bool,
    /// The executable of a surface extension. Empty for the other types.
    pub executable: PathBuf,
    pub kind: ExtensionType,
    /// The extension's folder.
    pub folder: PathBuf,
    /// The editor opens UTF-8 text and the core keeps the bytes (`text` in the manifest).
    pub text: bool,
    /// How the core shows the source of the text the editor opens (`textStyle`).
    pub text_style: TextStyle,
    /// The editor's tab has a Preview next to Edit (`preview`). It counts for a web editor with
    /// `text: true`, which also has Source, and for a surface editor, whose Preview is the media
    /// view and starts no process.
    pub preview_mode: bool,
    /// The editor shows its own export screen (`exportScreen`). A surface editor whose process
    /// declared `export.screen` in `hello` gets `showExport` from File > Export, which then has
    /// one "Export…" item instead of a list of formats.
    pub export_screen: bool,
    /// The figure module of the extension that draws the whole text (`figure`), for a text
    /// editor of a component extension. Always the name of a figure module of its component.
    pub figure: Option<String>,
    /// Whether the manifest says this editor is the default for its types.
    pub default: bool,
    pub component: Option<ComponentSpec>,
    pub web: Option<WebSpec>,
    pub languages: Vec<Language>,
    pub permissions: Vec<String>,
    /// The tools from `tools.json`, as MCP tool objects.
    pub tools: Vec<Value>,
    /// The file types the "+" menu creates with this editor.
    pub create: Vec<CreateEntry>,
    /// The extension's `contributes.fileTypes`: the badge and chip of its types, including types
    /// no editor of it opens. Every editor of the extension holds the same list.
    pub file_types: Vec<FileTypeDecl>,
    /// A default extension, which ships in the app (`bundled` in the manifest).
    pub bundled: bool,
    /// The formats the editor exports to (`exports` in the manifest), in manifest order. A
    /// surface extension's editor has them from its process. A component or web editor has them
    /// when it is a text editor and its extension has an exporter module.
    pub exports: Vec<ExportFormat>,
    /// The extension's exporter module. Every editor of a component or web extension holds the
    /// same one. Only an editor with `exports` uses it.
    pub exporter: Option<ExporterSpec>,
    /// The tool the agent's `import_files` hands paths to (`imports` in the manifest). Only a
    /// surface editor has it.
    pub imports: Option<ImportSpec>,
}

/// How a surface editor takes files by path from the agent (`imports` in the manifest).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportSpec {
    /// The editor's own import tool, marked `"agent": false` in `tools.json`. Margin calls it
    /// with the paths it allowed; the agent never reaches it.
    pub tool: String,
    /// One sentence for the agent: what `into` means in this editor.
    pub into: Option<String>,
}

/// One format a file editor exports to.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportFormat {
    /// Lowercase letters, digits and `-`, unique in the editor. The protocol, the chat tool and
    /// the CLI's `--format` use it.
    pub id: String,
    /// What the menu and listings show, for example "PDF".
    pub label: String,
    /// The file extension of the result, without the dot.
    pub extension: String,
    /// The media type of the result, for example `application/pdf`.
    pub media_type: String,
    /// The options the format takes (`options` in the manifest), in manifest order. Empty for a
    /// format without options.
    pub options: Vec<ExportOption>,
}

/// One option of an export format: a value the person or the agent sets before the export.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportOption {
    /// Lowercase letters, digits, `-` and `_`, unique in the format.
    pub id: String,
    /// What a listing shows, for example "Upper case".
    pub label: String,
    /// One sentence on what the option does, when the manifest gives one.
    pub description: Option<String>,
    pub kind: ExportOptionKind,
    /// The value used when none is given. It has the option's type and is inside its limits.
    pub default: Value,
}

/// The type of an [`ExportOption`], named `boolean`, `integer`, `number` or `choice` in JSON.
#[derive(Clone, Debug, PartialEq)]
pub enum ExportOptionKind {
    Boolean,
    Integer {
        min: Option<i64>,
        max: Option<i64>,
    },
    Number {
        min: Option<f64>,
        max: Option<f64>,
    },
    /// One of the listed strings.
    Choice {
        choices: Vec<String>,
    },
}

impl ExportOptionKind {
    /// The JSON type name the manifest and the listings use.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer { .. } => "integer",
            Self::Number { .. } => "number",
            Self::Choice { .. } => "choice",
        }
    }
}

/// The `order` of a create entry that gives none: after every entry that does.
pub const DEFAULT_CREATE_ORDER: i32 = 1000;

/// One file type an editor creates (`create` in the manifest): an entry in the "+" menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateEntry {
    /// What the menu says, for example "Board".
    pub label: String,
    /// The new file's extension, lowercase, without the dot. One the editor opens.
    pub extension: String,
    /// The file a new file starts as, inside the extension's folder. `None`: the new file is
    /// empty, and the editor opens zero bytes as a new document of the type (`"init": "empty"`).
    pub template: Option<PathBuf>,
    /// The submenu the entry sits in, for example "Code file". `None`: the menu's main list.
    pub group: Option<String>,
    /// Where the entry goes in the menu, lower first. Entries with the same number keep the
    /// order the extensions loaded in.
    pub order: i32,
}

impl CreateEntry {
    /// The bytes a new file of this type starts with.
    pub fn initial_bytes(&self) -> Result<Vec<u8>> {
        match &self.template {
            Some(template) => std::fs::read(template)
                .with_context(|| format!("reading the template {}", template.display())),
            None => Ok(Vec::new()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    id: String,
    #[serde(default, rename = "type")]
    kind: ExtensionType,
    #[serde(default)]
    margin_api: Option<u32>,
    #[serde(default)]
    component: Option<ManifestComponent>,
    #[serde(default)]
    web: Option<ManifestWeb>,
    #[serde(default)]
    exporter: Option<ManifestExporter>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    bundled: bool,
    #[serde(default)]
    contributes: Contributes,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contributes {
    #[serde(default)]
    file_editors: Vec<ManifestEditor>,
    #[serde(default)]
    languages: Vec<ManifestLanguage>,
    #[serde(default)]
    file_types: Vec<FileTypeDecl>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestComponent {
    module: String,
    world: String,
    #[serde(default)]
    modules: std::collections::BTreeMap<String, ManifestModule>,
    #[serde(default)]
    limits: ManifestLimits,
    #[serde(default)]
    breaks: String,
}

#[derive(Deserialize)]
struct ManifestModule {
    module: String,
    world: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLimits {
    #[serde(default)]
    memory_mb: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestExporter {
    module: String,
    world: String,
    #[serde(default)]
    memory_mb: Option<u32>,
}

#[derive(Deserialize)]
struct ManifestWeb {
    entry: String,
    #[serde(default)]
    inspector: Option<String>,
}

#[derive(Deserialize)]
struct ManifestLanguage {
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    selector: Vec<String>,
    #[serde(default)]
    grammar: Option<String>,
    #[serde(default)]
    highlights: Option<String>,
    #[serde(default)]
    injections: Option<String>,
    #[serde(default)]
    locals: Option<String>,
    #[serde(default)]
    injects: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestEditor {
    id: String,
    label: String,
    selector: Vec<String>,
    #[serde(default)]
    tools: Option<String>,
    /// Margin's addition: the selectors of the formats the editor can write.
    #[serde(default)]
    writes: Vec<String>,
    /// Margin's addition for surface editors: files of the types it opens but does not write
    /// open by path, with no bytes.
    #[serde(default)]
    opens_path: bool,
    #[serde(default)]
    executable: std::collections::HashMap<String, String>,
    #[serde(default)]
    text: bool,
    /// `"code"`, the default, shows the source of a text editor's files as code. An older
    /// `"prose"` means the same.
    #[serde(default)]
    text_style: TextStyle,
    /// The page can show as a browser does, without the editor's own marks on it.
    #[serde(default)]
    preview: bool,
    /// The editor has its own export screen. Only a surface editor uses it.
    #[serde(default)]
    export_screen: bool,
    /// The name of a figure module of the component that draws the whole text as the editor's
    /// rendered view.
    #[serde(default)]
    figure: Option<String>,
    #[serde(default)]
    default: bool,
    /// The file types the editor creates, for the "+" menu.
    #[serde(default)]
    create: Vec<ManifestCreate>,
    /// The formats the editor exports to. Read as a raw value, so one bad entry (or a field that
    /// is not a list) does not fail the whole manifest.
    #[serde(default)]
    exports: Value,
    /// How the editor imports files by path. Read as a raw value, so a bad entry loads with a
    /// warning and no import tool.
    #[serde(default)]
    imports: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestExport {
    id: String,
    label: String,
    extension: String,
    media_type: String,
    /// Read as a raw value, so one bad option is skipped and does not fail its format.
    #[serde(default)]
    options: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestOption {
    id: String,
    label: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    default: Value,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    choices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestCreate {
    label: String,
    extension: String,
    /// A file in the extension's folder that a new file is a copy of.
    #[serde(default)]
    template: Option<String>,
    /// `"empty"`: the new file has no bytes and the editor fills it in.
    #[serde(default)]
    init: Option<String>,
    /// The submenu the entry sits in.
    #[serde(default)]
    group: Option<String>,
    /// Where it goes in the menu, lower first.
    #[serde(default)]
    order: Option<i32>,
}

impl FileEditor {
    /// Whether `path` opens by path: the editor says `opensPath` and does not write the type of
    /// `path`, so the file is a source the editor reads itself (a video), not a document of the
    /// editor's own. The core sends no bytes for such a file and never reads it. A file of a
    /// type in `writes` (the editor's project file) opens with its bytes as any file does.
    pub fn opens_by_path(&self, path: &Path) -> bool {
        if !self.opens_path {
            return false;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        !self.writes.contains(&ext)
    }

    /// Where a save of `path` goes when the editor can't write its format: `<name>.<ext>` next
    /// to it, with the first extension the editor writes. `None` when it writes `path` itself.
    pub fn save_path(&self, path: &Path) -> Option<PathBuf> {
        let first = self.writes.first()?;
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        (!self.writes.contains(&ext)).then(|| free_sibling(&path.with_extension(first)))
    }
}

/// `path` when nothing is there yet, otherwise the first free `<name> 2.<ext>`, `<name> 3.<ext>`
/// and so on, so a save never replaces a file the person did not open.
pub fn free_sibling(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} {n}{ext}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Every file editor in the folder `MARGIN_EXTENSIONS_DIR` names, or none when it is unset.
pub fn from_env() -> Vec<FileEditor> {
    let Some(dir) = std::env::var_os(EXTENSIONS_DIR_ENV) else {
        return Vec::new();
    };
    load_dir(Path::new(&dir))
}

/// Every file editor of the extensions in `dir`. A broken extension is logged and skipped.
pub fn load_dir(dir: &Path) -> Vec<FileEditor> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        log::warn!("no extensions folder at {}", dir.display());
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST).is_file())
        .collect();
    folders.sort();
    let mut editors = Vec::new();
    for folder in folders {
        match load_extension(&folder) {
            Ok(found) => {
                for editor in &found {
                    log::info!(
                        "extension editor {} for {:?} at {}",
                        editor.id,
                        editor.extensions,
                        editor.executable.display()
                    );
                }
                editors.extend(found);
            }
            Err(err) => log::warn!("skipping the extension in {}: {err:#}", folder.display()),
        }
    }
    editors
}

/// The file editors of the extension in `folder`.
pub fn load_extension(folder: &Path) -> Result<Vec<FileEditor>> {
    let path = folder.join(MANIFEST);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let kind = manifest.kind;
    match manifest.margin_api {
        Some(api) if MARGIN_API.contains(&api) && api >= kind.margin_api() => {}
        other => bail!(
            "marginApi is {other:?}; a {kind:?} extension needs {} and Margin speaks {}",
            kind.margin_api(),
            MARGIN_API.end()
        ),
    }
    let component = match (kind, manifest.component) {
        (ExtensionType::Component, Some(c)) => {
            let module = folder.join(&c.module);
            if !module.is_file() {
                bail!("{} is missing", module.display());
            }
            let mut modules = Vec::new();
            for (name, m) in c.modules {
                modules.push((
                    name,
                    ModuleSpec {
                        module: folder.join(m.module),
                        world: m.world,
                    },
                ));
            }
            Some(ComponentSpec {
                module,
                world: c.world,
                modules,
                memory_mb: c.limits.memory_mb,
                breaks: c.breaks,
            })
        }
        // A component extension with no module only contributes languages.
        (ExtensionType::Component, None) if !manifest.contributes.languages.is_empty() => None,
        (ExtensionType::Component, None) => bail!("a component extension needs a component block"),
        _ => None,
    };
    let web = match (kind, manifest.web) {
        (ExtensionType::Web, Some(w)) => {
            if !folder.join(&w.entry).is_file() {
                bail!("{} is missing", folder.join(&w.entry).display());
            }
            if let Some(inspector) = &w.inspector
                && !folder.join(inspector).is_file()
            {
                bail!("{} is missing", folder.join(inspector).display());
            }
            Some(WebSpec {
                entry: w.entry,
                inspector: w.inspector,
            })
        }
        (ExtensionType::Web, None) => bail!("a web extension needs a web block"),
        _ => None,
    };
    let mut surface_exporter = false;
    let exporter = match (kind, manifest.exporter) {
        // The editors say so in `parse_exports`, which also drops their formats.
        (ExtensionType::Surface, Some(_)) => {
            surface_exporter = true;
            None
        }
        (_, Some(e)) => {
            let module = folder.join(&e.module);
            if !module.is_file() {
                bail!("{} is missing", module.display());
            }
            Some(ExporterSpec {
                module,
                world: e.world,
                memory_mb: e.memory_mb,
            })
        }
        (_, None) => None,
    };
    let languages: Vec<Language> = manifest
        .contributes
        .languages
        .into_iter()
        .map(|l| {
            let (mut extensions, mut file_names) = (Vec::new(), Vec::new());
            for selector in &l.selector {
                match selector.strip_prefix("*.") {
                    Some(ext) if !ext.contains(['*', '/']) => {
                        extensions.push(ext.to_ascii_lowercase())
                    }
                    Some(_) => log::warn!("selector {selector} is not supported"),
                    None => file_names.push(selector.clone()),
                }
            }
            Language {
                label: l.label.unwrap_or_else(|| l.id.clone()),
                id: l.id,
                extensions,
                file_names,
                grammar: l.grammar.map(|g| folder.join(g)),
                highlights: l.highlights.map(|g| folder.join(g)),
                injections: l.injections.map(|g| folder.join(g)),
                locals: l.locals.map(|g| folder.join(g)),
                injects: l.injects,
                aliases: l.aliases.iter().map(|a| a.to_ascii_lowercase()).collect(),
            }
        })
        .collect();
    let file_types = manifest.contributes.file_types;
    let mut editors = Vec::new();
    for editor in manifest.contributes.file_editors {
        let executable = if kind == ExtensionType::Surface {
            let executable = editor
                .executable
                .get(PLATFORM)
                .with_context(|| format!("{} has no {PLATFORM} executable", editor.id))?;
            let executable = folder.join(executable);
            if !executable.is_file() {
                bail!("{} is missing", executable.display());
            }
            executable
        } else if !editor.executable.is_empty() {
            bail!(
                "{} names an executable, which only a surface extension may",
                editor.id
            );
        } else {
            PathBuf::new()
        };
        let tools = match &editor.tools {
            Some(file) => read_tools(&folder.join(file))?,
            None => Vec::new(),
        };
        let mut extensions = Vec::new();
        let mut file_names = Vec::new();
        for selector in &editor.selector {
            match selector.strip_prefix("*.") {
                Some(ext) if !ext.contains(['*', '/']) => extensions.push(ext.to_ascii_lowercase()),
                Some(_) => log::warn!("selector {selector} is not supported"),
                None => file_names.push(selector.clone()),
            }
        }
        let writes: Vec<String> = editor
            .writes
            .iter()
            .filter_map(|w| w.strip_prefix("*."))
            .map(str::to_ascii_lowercase)
            .collect();
        let opens_path = editor.opens_path && {
            let ok = kind == ExtensionType::Surface && !writes.is_empty();
            if !ok {
                log::warn!(
                    "{}.{}: opensPath needs a surface editor with `writes`; ignored",
                    manifest.id,
                    editor.id
                );
            }
            ok
        };
        let mut create = Vec::new();
        for entry in editor.create {
            let extension = entry.extension.trim_start_matches('.').to_ascii_lowercase();
            if !extensions.contains(&extension) {
                log::warn!(
                    "{} creates .{extension}, which it does not open; skipped",
                    editor.id
                );
                continue;
            }
            let template = match (entry.template, entry.init.as_deref()) {
                (Some(file), None) => {
                    let template = folder.join(file);
                    if !template.is_file() {
                        log::warn!("{} is missing; {} skipped", template.display(), entry.label);
                        continue;
                    }
                    Some(template)
                }
                (None, Some("empty")) => None,
                _ => {
                    log::warn!(
                        "{}: create entry {} needs either a template or \"init\": \"empty\"",
                        editor.id,
                        entry.label
                    );
                    continue;
                }
            };
            create.push(CreateEntry {
                label: entry.label,
                extension,
                template,
                group: entry.group.filter(|g| !g.trim().is_empty()),
                order: entry.order.unwrap_or(DEFAULT_CREATE_ORDER),
            });
        }
        let editor_name = format!("{}.{}", manifest.id, editor.id);
        let export_entries = match editor.exports {
            Value::Array(entries) => entries,
            Value::Null => Vec::new(),
            _ => {
                log::warn!("{editor_name}: exports is not a list; ignored");
                Vec::new()
            }
        };
        let (exports, export_warnings) = parse_exports(
            &editor_name,
            kind,
            editor.text,
            exporter.is_some(),
            surface_exporter,
            export_entries,
        );
        for warning in export_warnings {
            log::warn!("{warning}");
        }
        let (imports, import_warning) = parse_imports(&editor_name, kind, &editor.imports);
        if let Some(warning) = import_warning {
            log::warn!("{warning}");
        }
        let declared_figure = editor.figure.is_some();
        let figure = editor.figure.filter(|name| {
            let ok = editor.text
                && component.as_ref().is_some_and(|c| {
                    c.modules
                        .iter()
                        .any(|(n, m)| n == name && m.world.starts_with("margin:ext/figure@"))
                });
            if !ok {
                log::warn!(
                    "{}.{}: figure \"{name}\" is not a figure module of a text editor; the \
                     editor opens as plain text",
                    manifest.id,
                    editor.id
                );
            }
            ok
        });
        // An editor whose figure is not valid opens plain text. Its extension's component is
        // another editor's (a blocks editor), so it must not carry it into the registry.
        let component = if declared_figure && figure.is_none() {
            None
        } else {
            component.clone()
        };
        editors.push(FileEditor {
            id: format!("{}.{}", manifest.id, editor.id),
            extension: manifest.id.clone(),
            label: editor.label,
            extensions,
            file_names,
            writes,
            opens_path,
            executable,
            kind,
            folder: folder.to_path_buf(),
            text: editor.text,
            text_style: editor.text_style,
            preview_mode: editor.preview
                && match kind {
                    ExtensionType::Web => editor.text,
                    ExtensionType::Surface => true,
                    _ => false,
                },
            export_screen: editor.export_screen && kind == ExtensionType::Surface,
            figure,
            default: editor.default,
            component,
            web: web.clone(),
            languages: languages.clone(),
            permissions: manifest.permissions.clone(),
            tools,
            create,
            file_types: file_types.clone(),
            bundled: manifest.bundled,
            exports,
            exporter: exporter.clone(),
            imports,
        });
    }
    Ok(editors)
}

/// The editor's `imports`, and a warning when it is present but unusable. Only a surface editor
/// imports; `{"tool": "<name>", "into": "<sentence>"}` with a non-empty tool name.
fn parse_imports(
    editor: &str,
    kind: ExtensionType,
    value: &Value,
) -> (Option<ImportSpec>, Option<String>) {
    if value.is_null() {
        return (None, None);
    }
    if kind != ExtensionType::Surface {
        return (
            None,
            Some(format!("{editor}: imports need a surface editor; ignored")),
        );
    }
    let tool = value
        .get("tool")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tool| !tool.is_empty());
    let Some(tool) = tool else {
        return (
            None,
            Some(format!(
                "{editor}: imports must be an object with a \"tool\" name; ignored"
            )),
        );
    };
    let into = value
        .get("into")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|into| !into.is_empty())
        .map(str::to_string);
    (
        Some(ImportSpec {
            tool: tool.to_string(),
            into,
        }),
        None,
    )
}

/// The valid entries of an editor's `exports`, in order, and a warning for everything skipped.
/// A surface editor's formats come from its manifest alone. A component or web editor keeps
/// them only when it is a text editor (`text`) and its extension has an exporter module
/// (`has_exporter`), because the core's text is what the module exports.
fn parse_exports(
    editor: &str,
    kind: ExtensionType,
    text: bool,
    has_exporter: bool,
    surface_exporter: bool,
    entries: Vec<Value>,
) -> (Vec<ExportFormat>, Vec<String>) {
    let mut formats: Vec<ExportFormat> = Vec::new();
    let mut warnings = Vec::new();
    if entries.is_empty() {
        return (formats, warnings);
    }
    if surface_exporter {
        warnings.push(format!(
            "{editor}: an exporter module needs a component or web extension; exports ignored"
        ));
        return (formats, warnings);
    }
    if kind != ExtensionType::Surface {
        if !has_exporter {
            warnings.push(format!(
                "{editor}: exports need an exporter module; ignored"
            ));
            return (formats, warnings);
        }
        if !text {
            warnings.push(format!(
                "{editor}: exports need a text editor (\"text\": true); ignored"
            ));
            return (formats, warnings);
        }
    }
    for (index, entry) in entries.into_iter().enumerate() {
        let name = entry
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| format!("#{}", index + 1), str::to_string);
        let parsed: ManifestExport = match serde_json::from_value(entry) {
            Ok(parsed) => parsed,
            Err(error) => {
                warnings.push(format!("{editor}: export {name} skipped: {error}"));
                continue;
            }
        };
        let valid_id = !parsed.id.is_empty()
            && parsed
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        let extension = parsed
            .extension
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let problem = if !valid_id {
            Some("its id may only have lowercase letters, digits and -")
        } else if formats.iter().any(|f| f.id == parsed.id) {
            Some("its id is already used")
        } else if parsed.label.trim().is_empty() {
            Some("it has no label")
        } else if extension.is_empty() || extension.contains(['/', '\\', '.']) {
            Some("its extension is empty or not a plain extension")
        } else if parsed.media_type.trim().is_empty() {
            Some("it has no media type")
        } else {
            None
        };
        if let Some(problem) = problem {
            warnings.push(format!("{editor}: export {name} skipped, {problem}"));
            continue;
        }
        formats.push(ExportFormat {
            id: parsed.id,
            label: parsed.label,
            extension,
            media_type: parsed.media_type,
            options: parse_options(editor, &name, parsed.options, &mut warnings),
        });
    }
    (formats, warnings)
}

/// The valid options of one format, in order, and a warning for each one skipped.
fn parse_options(
    editor: &str,
    format: &str,
    raw: Value,
    warnings: &mut Vec<String>,
) -> Vec<ExportOption> {
    let entries = match raw {
        Value::Null => return Vec::new(),
        Value::Array(entries) => entries,
        _ => {
            warnings.push(format!(
                "{editor}: options of export {format} ignored, they are not a list"
            ));
            return Vec::new();
        }
    };
    let mut options: Vec<ExportOption> = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let name = entry
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| format!("#{}", index + 1), str::to_string);
        let skipped =
            |why: &str| format!("{editor}: option {name} of export {format} skipped, {why}");
        let parsed: ManifestOption = match serde_json::from_value(entry) {
            Ok(parsed) => parsed,
            Err(error) => {
                warnings.push(skipped(&error.to_string()));
                continue;
            }
        };
        if parsed.id.is_empty()
            || !parsed
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            warnings.push(skipped(
                "its id may only have lowercase letters, digits, - and _",
            ));
            continue;
        }
        if options.iter().any(|o| o.id == parsed.id) {
            warnings.push(skipped("its id is already used"));
            continue;
        }
        if parsed.label.trim().is_empty() {
            warnings.push(skipped("it has no label"));
            continue;
        }
        let kind = match option_kind(&parsed) {
            Ok(kind) => kind,
            Err(why) => {
                warnings.push(skipped(&why));
                continue;
            }
        };
        let default = if parsed.default.is_null() {
            match &kind {
                ExportOptionKind::Boolean => Value::Bool(false),
                _ => {
                    warnings.push(skipped("it has no default"));
                    continue;
                }
            }
        } else {
            parsed.default.clone()
        };
        let default = match crate::export::check_option_value(&kind, &default) {
            Ok(default) => default,
            Err(why) => {
                warnings.push(skipped(&format!("its default is wrong, {why}")));
                continue;
            }
        };
        options.push(ExportOption {
            id: parsed.id,
            label: parsed.label,
            description: parsed.description.filter(|d| !d.trim().is_empty()),
            kind,
            default,
        });
    }
    options
}

fn option_kind(option: &ManifestOption) -> std::result::Result<ExportOptionKind, String> {
    let whole = |v: Option<f64>| match v {
        None => Ok(None),
        Some(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Ok(Some(n as i64)),
        Some(_) => Err("min and max of an integer must be whole numbers".to_string()),
    };
    let kind = match option.kind.as_str() {
        "boolean" => ExportOptionKind::Boolean,
        "integer" => ExportOptionKind::Integer {
            min: whole(option.min)?,
            max: whole(option.max)?,
        },
        "number" => ExportOptionKind::Number {
            min: option.min,
            max: option.max,
        },
        "choice" => {
            if option.choices.is_empty() {
                return Err("a choice needs `choices`".into());
            }
            ExportOptionKind::Choice {
                choices: option.choices.clone(),
            }
        }
        other => {
            return Err(format!(
                "its type {other:?} is not boolean, integer, number or choice"
            ));
        }
    };
    if let (Some(min), Some(max)) = (option.min, option.max)
        && min > max
    {
        return Err("its min is above its max".into());
    }
    Ok(kind)
}

fn read_tools(path: &Path) -> Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    value
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .with_context(|| format!("{} has no tools list", path.display()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::Path;

    /// A copy of `from` without the build outputs, with an empty placeholder for each file in
    /// `placeholders`, so the loader reads the checked-in manifest without a built module.
    fn copy_source(from: &Path, to: &Path, placeholders: &[&str]) {
        const BUILT: &[&str] = &["target", "node_modules", "export.wasm"];
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if BUILT.iter().any(|b| name == *b) {
                continue;
            }
            let target = to.join(&name);
            if entry.file_type().unwrap().is_dir() {
                copy_source(&entry.path(), &target, &[]);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
        for name in placeholders {
            std::fs::write(to.join(name), b"").unwrap();
        }
    }

    #[test]
    fn only_the_html_editor_has_a_preview() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions");
        // export.wasm is built, not checked in (the Windows core job has none), and the loader
        // only checks that it is there.
        let dir = tempfile::tempdir().unwrap();
        copy_source(
            &root.join("html"),
            &dir.path().join("html"),
            &["export.wasm"],
        );
        let html = load_extension(&dir.path().join("html")).unwrap();
        assert!(!html.is_empty());
        assert!(html.iter().filter(|e| e.text).all(|e| e.preview_mode));
        // The Markdown extension's module is built, not checked in, so its manifest is read as
        // JSON: no editor of it asks for a preview.
        let text = std::fs::read_to_string(root.join("markdown").join(MANIFEST)).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();
        let editors = json["contributes"]["fileEditors"].as_array().unwrap();
        assert!(!editors.is_empty());
        assert!(editors.iter().all(|e| e.get("preview").is_none()));
    }

    use super::*;

    #[test]
    fn loads_an_extension_with_its_selectors_and_tools() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("figcraft");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/figcraft-margin"), b"").unwrap();
        std::fs::create_dir_all(ext.join("templates")).unwrap();
        std::fs::write(ext.join("templates/board.figcraft"), b"PK board").unwrap();
        std::fs::write(
            ext.join("tools.json"),
            r#"{"tools":[{"name":"get_node","annotations":{"readOnlyHint":true}}]}"#,
        )
        .unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"figcraft","name":"FigCraft","version":"0.21.0","marginApi":1,
            "contributes":{"fileEditors":[{"id":"board","label":"Boards",
            "selector":["*.figcraft","*.JAM","Board"],"writes":["*.figcraft"],"binary":true,"tools":"tools.json",
            "create":[{"label":"Board","extension":"figcraft","template":"templates/board.figcraft"},
              {"label":"Jam","extension":"JAM","init":"empty"},
              {"label":"Missing","extension":"figcraft","template":"templates/none.figcraft"},
              {"label":"Other type","extension":"png","init":"empty"}],
            "executable":{"macos-arm64":"bin/figcraft-margin"}}]}}"#
                .replace("macos-arm64", PLATFORM),
        )
        .unwrap();
        // A folder without a manifest is not an extension.
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        let editors = load_dir(dir.path());
        assert_eq!(editors.len(), 1);
        let editor = &editors[0];
        assert_eq!(editor.id, "figcraft.board");
        assert_eq!(editor.extensions, vec!["figcraft", "jam"]);
        assert_eq!(editor.file_names, vec!["Board"]);
        assert_eq!(editor.tools.len(), 1);
        // Entries with a missing template or a type the editor does not open are skipped.
        let created: Vec<_> = editor
            .create
            .iter()
            .map(|c| (c.label.as_str(), c.extension.as_str()))
            .collect();
        assert_eq!(created, vec![("Board", "figcraft"), ("Jam", "jam")]);
        assert_eq!(editor.create[0].initial_bytes().unwrap(), b"PK board");
        assert!(editor.create[1].initial_bytes().unwrap().is_empty());
        assert!(editor.executable.ends_with("bin/figcraft-margin"));
        assert_eq!(
            editor.save_path(Path::new("/b/retro.jam")),
            Some(PathBuf::from("/b/retro.figcraft"))
        );
        assert_eq!(editor.save_path(Path::new("/b/retro.figcraft")), None);
        // An existing file is never the target.
        std::fs::write(dir.path().join("retro.figcraft"), b"mine").unwrap();
        assert_eq!(
            editor.save_path(&dir.path().join("retro.jam")),
            Some(dir.path().join("retro 2.figcraft"))
        );
    }

    fn export_entries(json: &str) -> Vec<Value> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn exports_that_are_not_a_list_do_not_fail_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("e");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        std::fs::write(
            ext.join("margin-extension.json"),
            format!(
                r#"{{"id":"x","name":"X","version":"1.0.0","type":"surface","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                "label":"E","selector":["*.x"],"exports":{{"id":"a"}},"executable":{{"{PLATFORM}":"bin/x"}}}}]}}}}"#
            ),
        )
        .unwrap();
        assert!(load_extension(&ext).unwrap()[0].exports.is_empty());
    }

    #[test]
    fn imports_load_for_a_surface_editor_and_a_bad_field_loads_with_no_import_tool() {
        let surface = ExtensionType::Surface;
        let (spec, warning) = parse_imports(
            "x.e",
            surface,
            &serde_json::json!({"tool": "media_import", "into": " A bin. "}),
        );
        assert_eq!(
            spec,
            Some(ImportSpec {
                tool: "media_import".into(),
                into: Some("A bin.".into())
            })
        );
        assert!(warning.is_none());
        let (spec, _) = parse_imports("x.e", surface, &serde_json::json!({"tool": "t"}));
        assert_eq!(spec.unwrap().into, None);
        assert_eq!(parse_imports("x.e", surface, &Value::Null), (None, None));
        for bad in [
            serde_json::json!("media_import"),
            serde_json::json!([1]),
            serde_json::json!({"into": "A bin."}),
            serde_json::json!({"tool": ""}),
            serde_json::json!({"tool": 3}),
        ] {
            let (spec, warning) = parse_imports("x.e", surface, &bad);
            assert!(spec.is_none(), "{bad}");
            assert!(warning.unwrap().contains("x.e"), "{bad}");
        }
        let (spec, warning) =
            parse_imports("x.e", ExtensionType::Web, &serde_json::json!({"tool": "t"}));
        assert!(spec.is_none() && warning.is_some());
    }

    #[test]
    fn a_loaded_editor_has_its_imports_and_none_without_a_usable_field() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |imports: &str| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.x"],{imports}"executable":{{"{PLATFORM}":"bin/x"}}}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(r#""imports":{"tool":"media_import","into":"A bin."},"#);
        let spec = load_extension(&ext).unwrap()[0].imports.clone().unwrap();
        assert_eq!(spec.tool, "media_import");
        assert_eq!(spec.into.as_deref(), Some("A bin."));
        for bad in [
            r#""imports":"media_import","#,
            r#""imports":{"into":"x"},"#,
            "",
        ] {
            write(bad);
            assert!(load_extension(&ext).unwrap()[0].imports.is_none(), "{bad}");
        }
    }

    #[test]
    fn exports_keep_the_valid_entries_in_order_and_warn_about_the_bad_one() {
        let entries = export_entries(
            r#"[{"id":"pdf","label":"PDF","extension":"pdf","mediaType":"application/pdf"},
            {"id":"Bad Id","label":"Bad","extension":"x","mediaType":"x/y"},
            {"id":"png","label":"PNG","extension":".PNG","mediaType":"image/png"},
            {"id":"pdf","label":"Again","extension":"pdf","mediaType":"application/pdf"},
            {"id":"nomedia","label":"No media","extension":"x"}]"#,
        );
        let (formats, warnings) =
            parse_exports("x.e", ExtensionType::Surface, false, false, false, entries);
        let ids: Vec<_> = formats.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["pdf", "png"]);
        assert_eq!(formats[1].extension, "png");
        assert_eq!(formats[1].media_type, "image/png");
        assert_eq!(warnings.len(), 3);
        assert!(warnings[0].contains("Bad Id"), "{warnings:?}");
        assert!(warnings[1].contains("already used"), "{warnings:?}");
        assert!(warnings[2].contains("nomedia"), "{warnings:?}");
    }

    #[test]
    fn a_loaded_editor_has_its_exports_and_none_without_the_field() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |exports: &str| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.x"],{exports}"executable":{{"{PLATFORM}":"bin/x"}}}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(
            r#""exports":[{"id":"a","label":"A","extension":"a","mediaType":"a/a"},
            {"id":"BAD","label":"B","extension":"b","mediaType":"b/b"},
            {"id":"c","label":"C","extension":"c","mediaType":"c/c"}],"#,
        );
        let editors = load_extension(&ext).unwrap();
        let ids: Vec<_> = editors[0].exports.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
        write("");
        assert!(load_extension(&ext).unwrap()[0].exports.is_empty());
    }

    #[test]
    fn export_options_load_with_their_types_and_a_bad_one_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |extra: &str, options: &str| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.x"],{extra}"executable":{{"{PLATFORM}":"bin/x"}},
                    "exports":[{{"id":"a","label":"A","extension":"a","mediaType":"a/a",
                    "options":{options}}}]}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(
            r#""exportScreen":true,"#,
            r#"[{"id":"upper","label":"Upper","type":"boolean"},
            {"id":"width","label":"Width","type":"integer","min":1,"max":9,"default":3,
             "description":"The width."},
            {"id":"scale","label":"Scale","type":"number","min":0.5,"default":1.5},
            {"id":"mode","label":"Mode","type":"choice","choices":["a","b"],"default":"b"},
            {"id":"BAD","label":"Bad","type":"boolean"},
            {"id":"width","label":"Again","type":"boolean"},
            {"id":"nodefault","label":"No default","type":"integer"},
            {"id":"outside","label":"Outside","type":"integer","max":2,"default":5},
            {"id":"nochoice","label":"No choice","type":"choice","choices":[],"default":"x"},
            {"id":"weird","label":"Weird","type":"colour","default":1},
            {"label":"No id","type":"boolean"}]"#,
        );
        let editor = load_extension(&ext).unwrap().remove(0);
        assert!(editor.export_screen);
        let options = &editor.exports[0].options;
        let ids: Vec<_> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, vec!["upper", "width", "scale", "mode"]);
        assert_eq!(options[0].kind, ExportOptionKind::Boolean);
        assert_eq!(options[0].default, Value::Bool(false));
        assert_eq!(
            options[1].kind,
            ExportOptionKind::Integer {
                min: Some(1),
                max: Some(9)
            }
        );
        assert_eq!(options[1].default, serde_json::json!(3));
        assert_eq!(options[1].description.as_deref(), Some("The width."));
        assert_eq!(
            options[2].kind,
            ExportOptionKind::Number {
                min: Some(0.5),
                max: None
            }
        );
        assert_eq!(
            options[3].kind,
            ExportOptionKind::Choice {
                choices: vec!["a".into(), "b".into()]
            }
        );
        assert_eq!(options[3].default, serde_json::json!("b"));
        // No `exportScreen` and no `options`: both are off and empty.
        write("", "null");
        let editor = load_extension(&ext).unwrap().remove(0);
        assert!(!editor.export_screen);
        assert!(editor.exports[0].options.is_empty());
    }

    #[test]
    fn bad_options_give_one_warning_each() {
        let entries = vec![serde_json::json!({
            "id": "a", "label": "A", "extension": "a", "mediaType": "a/a",
            "options": [
                {"id": "ok", "label": "Ok", "type": "boolean"},
                {"id": "ok", "label": "Twice", "type": "boolean"},
                {"id": "bad", "label": "Bad", "type": "integer", "default": "x"}
            ]
        })];
        let (formats, warnings) =
            parse_exports("e", ExtensionType::Surface, false, false, false, entries);
        assert_eq!(formats[0].options.len(), 1);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("already used"), "{warnings:?}");
        assert!(warnings[1].contains("default is wrong"), "{warnings:?}");
    }

    /// `opensPath` marks the files the editor does not write as opened by path. The editor's own
    /// types keep their bytes, and the field means nothing without `writes`.
    #[test]
    fn opens_path_covers_only_the_types_the_editor_does_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |extra: &str| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.vid","*.proj"],{extra}"executable":{{"{PLATFORM}":"bin/x"}}}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(r#""writes":["*.proj"],"opensPath":true,"#);
        let editor = load_extension(&ext).unwrap().remove(0);
        assert!(editor.opens_path);
        assert!(editor.opens_by_path(Path::new("/a/clip.vid")));
        assert!(editor.opens_by_path(Path::new("/a/CLIP.VID")));
        assert!(!editor.opens_by_path(Path::new("/a/clip.proj")));
        assert!(!editor.opens_by_path(Path::new("/a/CLIP.PROJ")));
        // Without the field nothing opens by path.
        write(r#""writes":["*.proj"],"#);
        let editor = load_extension(&ext).unwrap().remove(0);
        assert!(!editor.opens_by_path(Path::new("/a/clip.vid")));
        // With no `writes` every type is the editor's own, so the field is ignored.
        write(r#""opensPath":true,"#);
        let editor = load_extension(&ext).unwrap().remove(0);
        assert!(!editor.opens_path);
        assert!(!editor.opens_by_path(Path::new("/a/clip.vid")));
    }

    /// Whether a manifest with `preview` and `media` types gives the editor `preview_mode`, and
    /// the registry marks only the files whose type has a media kind as showing a Preview.
    #[test]
    fn a_surface_editor_can_declare_a_preview() {
        use crate::editors::{EditorKind, EditorRegistry, MediaKind};
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |preview: &str| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.pic","*.own"],{preview}"executable":{{"{PLATFORM}":"bin/x"}}}}],
                    "fileTypes":[{{"selector":["*.pic"],"media":"image"}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(r#""preview":true,"#);
        let editors = load_extension(&ext).unwrap();
        assert!(editors[0].preview_mode);
        let editors: Vec<_> = editors
            .into_iter()
            .map(|e| (0, std::sync::Arc::new(e)))
            .collect();
        let registry = EditorRegistry::empty().with_extensions(&editors);
        let pic = registry.resolve(Path::new("a.pic"), None);
        assert_eq!(pic.kind, EditorKind::Extension(0));
        assert_eq!(pic.preview, Some(MediaKind::Image));
        // A type with no media kind opens in the editor, with no Preview.
        let own = registry.resolve(Path::new("a.own"), None);
        assert_eq!(own.kind, EditorKind::Extension(0));
        assert_eq!(own.preview, None);
        // Without `preview` the editor has none, whatever its types are.
        write("");
        let editors = load_extension(&ext).unwrap();
        assert!(!editors[0].preview_mode);
        let editors: Vec<_> = editors
            .into_iter()
            .map(|e| (0, std::sync::Arc::new(e)))
            .collect();
        let registry = EditorRegistry::empty().with_extensions(&editors);
        assert_eq!(registry.resolve(Path::new("a.pic"), None).preview, None);
    }

    const PDF: &str =
        r#"[{"id":"pdf","label":"PDF","extension":"pdf","mediaType":"application/pdf"}]"#;

    #[test]
    fn a_text_editor_with_an_exporter_keeps_its_formats_in_order() {
        let entries = r#"[{"id":"b","label":"B","extension":"b","mediaType":"b/b"},
            {"id":"a","label":"A","extension":"a","mediaType":"a/a"}]"#;
        for kind in [ExtensionType::Component, ExtensionType::Web] {
            let (formats, warnings) =
                parse_exports("x.e", kind, true, true, false, export_entries(entries));
            let ids: Vec<_> = formats.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(ids, vec!["b", "a"]);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }

    #[test]
    fn exports_without_an_exporter_or_a_text_editor_are_ignored_with_a_warning() {
        for kind in [ExtensionType::Component, ExtensionType::Web] {
            let (formats, warnings) =
                parse_exports("x.e", kind, true, false, false, export_entries(PDF));
            assert!(formats.is_empty());
            assert_eq!(
                warnings,
                vec!["x.e: exports need an exporter module; ignored"]
            );
            let (formats, warnings) =
                parse_exports("x.e", kind, false, true, false, export_entries(PDF));
            assert!(formats.is_empty());
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].starts_with("x.e: "), "{warnings:?}");
            assert!(warnings[0].contains("text"), "{warnings:?}");
        }
    }

    fn exporter_extension(kind: &str, editor_extra: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        std::fs::write(ext.join("e.wasm"), b"").unwrap();
        std::fs::write(ext.join("x.html"), b"").unwrap();
        let body = match kind {
            "component" => r#""component":{"module":"e.wasm","world":"w"},"#,
            "web" => r#""web":{"entry":"x.html"},"#,
            _ => "",
        };
        let executable = if kind == "surface" {
            format!(r#""executable":{{"{PLATFORM}":"bin/x"}},"#)
        } else {
            String::new()
        };
        std::fs::write(
            ext.join(MANIFEST),
            format!(
                r#"{{"id":"x","type":"{kind}","marginApi":2,{body}
                "exporter":{{"module":"e.wasm","world":"margin:ext/exporter@0.1.0","memoryMb":64}},
                "contributes":{{"fileEditors":[{{"id":"e","label":"E","selector":["*.x"],
                {editor_extra}{executable}"exports":{PDF}}}]}}}}"#
            ),
        )
        .unwrap();
        (dir, ext)
    }

    #[test]
    fn a_loaded_component_or_web_text_editor_has_the_exporter_and_its_formats() {
        for kind in ["component", "web"] {
            let (_dir, ext) = exporter_extension(kind, r#""text":true,"#);
            let editors = load_extension(&ext).unwrap();
            assert_eq!(editors[0].exports.len(), 1, "{kind}");
            let spec = editors[0].exporter.as_ref().unwrap();
            assert_eq!(spec.module, ext.join("e.wasm"));
            assert_eq!(spec.world, "margin:ext/exporter@0.1.0");
            assert_eq!(spec.memory_mb, Some(64));
        }
    }

    #[test]
    fn an_older_prose_text_style_loads_and_shows_as_code() {
        for style in ["prose", "code"] {
            let (_dir, ext) = exporter_extension(
                "component",
                &format!(r#""text":true,"textStyle":"{style}","#),
            );
            let editors = load_extension(&ext).unwrap();
            assert_eq!(editors[0].text_style, TextStyle::Code, "{style}");
        }
    }

    #[test]
    fn a_loaded_editor_that_is_not_text_loses_its_formats() {
        let (_dir, ext) = exporter_extension("component", "");
        assert!(load_extension(&ext).unwrap()[0].exports.is_empty());
    }

    #[test]
    fn a_surface_extension_ignores_an_exporter() {
        let (_dir, ext) = exporter_extension("surface", "");
        let editors = load_extension(&ext).unwrap();
        assert!(editors[0].exporter.is_none());
        assert!(editors[0].exports.is_empty());
        let (formats, warnings) = parse_exports(
            "x.e",
            ExtensionType::Surface,
            false,
            false,
            true,
            export_entries(PDF),
        );
        assert!(formats.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("x.e: "), "{warnings:?}");
    }

    #[test]
    fn a_missing_executable_skips_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"x","marginApi":1,"contributes":{"fileEditors":[{"id":"e","label":"E",
            "selector":["*.x"],"executable":{"macos-arm64":"bin/x"}}]}}"#
                .replace("macos-arm64", PLATFORM),
        )
        .unwrap();
        assert!(load_dir(dir.path()).is_empty());
    }

    #[test]
    fn a_manifest_without_a_type_is_a_surface_extension_and_needs_marginapi_1() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        let write = |api: u32| {
            std::fs::write(
                ext.join(MANIFEST),
                format!(
                    r#"{{"id":"x","marginApi":{api},"contributes":{{"fileEditors":[{{"id":"e",
                    "label":"E","selector":["*.x"],"executable":{{"{PLATFORM}":"bin/x"}}}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write(1);
        let editors = load_extension(&ext).unwrap();
        assert_eq!(editors[0].kind, ExtensionType::Surface);
        write(3);
        assert!(load_extension(&ext).is_err());
    }

    #[test]
    fn component_and_web_manifests_load_their_blocks_and_languages() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("code");
        std::fs::create_dir_all(ext.join("grammars")).unwrap();
        std::fs::write(ext.join("code.wasm"), b"").unwrap();
        std::fs::write(ext.join("mermaid.wasm"), b"").unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"code","type":"component","marginApi":2,"permissions":["files.pick"],
            "component":{"module":"code.wasm","world":"margin:ext/text-editor@0.1.0",
              "modules":{"mermaid":{"module":"mermaid.wasm","world":"margin:ext/figure@0.1.0"}},
              "limits":{"memoryMb":128}},
            "contributes":{"fileEditors":[{"id":"editor","label":"Code","selector":["*.rs","Makefile"],
              "default":true,"text":true}],
              "languages":[{"id":"rust","label":"Rust","selector":["*.rs"],"aliases":["RS","Rustlang"],
                "grammar":"grammars/rust.wasm","highlights":"queries/rust/highlights.scm"}]}}"#,
        )
        .unwrap();
        let editors = load_extension(&ext).unwrap();
        let editor = &editors[0];
        assert_eq!(editor.kind, ExtensionType::Component);
        assert!(editor.text && editor.default);
        let component = editor.component.as_ref().unwrap();
        assert_eq!(component.memory_mb, Some(128));
        assert_eq!(component.modules[0].0, "mermaid");
        assert_eq!(editor.languages[0].extensions, ["rs"]);
        assert_eq!(editor.languages[0].aliases, ["rs", "rustlang"]);
        assert!(
            editor.languages[0]
                .grammar
                .as_ref()
                .unwrap()
                .ends_with("grammars/rust.wasm")
        );
        assert_eq!(editor.permissions, ["files.pick"]);
        assert_eq!(editor.file_names, ["Makefile"]);
        // A component extension may not name an executable, and needs marginApi 2.
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"code","type":"component","marginApi":1,
            "component":{"module":"code.wasm","world":"w"},
            "contributes":{"fileEditors":[{"id":"e","label":"E","selector":["*.rs"]}]}}"#,
        )
        .unwrap();
        assert!(load_extension(&ext).is_err());
    }

    #[test]
    fn a_manifest_without_the_file_type_fields_loads_with_their_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("old");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("index.html"), b"<html></html>").unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"old","type":"web","marginApi":2,"web":{"entry":"index.html"},
            "contributes":{"fileEditors":[{"id":"e","label":"E","selector":["*.old"],"text":true,
              "create":[{"label":"Old","extension":"old","init":"empty"},
                {"label":"Older","extension":"old","init":"empty","order":3,"group":"Ancient"}]}]}}"#,
        )
        .unwrap();
        let editors = load_extension(&ext).unwrap();
        let editor = &editors[0];
        assert!(editor.file_types.is_empty() && !editor.bundled);
        assert_eq!(editor.create[0].group, None);
        assert_eq!(editor.create[0].order, DEFAULT_CREATE_ORDER);
        assert_eq!(editor.create[1].group.as_deref(), Some("Ancient"));
        assert_eq!(editor.create[1].order, 3);
        // Its types get the neutral badge and the Other chip.
        let table =
            crate::file_types::FileTypes::build(&[std::sync::Arc::new(editors[0].clone())], &[]);
        let badge = table.badge(Path::new("a.old"));
        assert_eq!((badge.letter.as_ref(), badge.color), ("F", 0x6e7781));
        assert_eq!(table.group(Path::new("a.old")).label(), "Other");
    }

    #[test]
    fn file_types_load_with_their_badge_and_category_and_drop_what_is_not_valid() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("kinds");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("index.html"), b"<html></html>").unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r##"{"id":"kinds","type":"web","marginApi":2,"bundled":true,"web":{"entry":"index.html"},
            "contributes":{"fileEditors":[{"id":"e","label":"E","selector":["*.kind"],"text":true}],
              "fileTypes":[
                {"selector":["*.KIND","*.kin"],"badge":{"letter":"K","color":"#A1b2C3"},
                 "category":{"label":"Kinds","order":77,"inSentence":"kinds"}},
                {"selector":["*.long"],"badge":{"letter":"Lng","color":"#112233"},
                 "category":{"label":"Longs","order":78}},
                {"selector":["*.dim"],"badge":{"letter":"D","color":"grey"}}]}}"##,
        )
        .unwrap();
        let editors = load_extension(&ext).unwrap();
        let editor = &editors[0];
        assert!(editor.bundled);
        let types = &editor.file_types;
        assert_eq!(types.len(), 3);
        assert_eq!(types[0].extensions, ["kind", "kin"]);
        assert_eq!(types[0].badge, Some(("K".to_string(), 0xa1b2c3)));
        let category = types[0].category.as_ref().unwrap();
        assert_eq!(
            (
                category.label.as_str(),
                category.order,
                category.in_sentence.as_deref()
            ),
            ("Kinds", 77, Some("kinds"))
        );
        // A letter of three characters and a colour that is not #rrggbb drop the badge only.
        assert_eq!(types[1].badge, None);
        assert_eq!(types[1].category.as_ref().map(|c| c.order), Some(78));
        assert_eq!(types[2].badge, None);
        assert_eq!(types[2].category, None);
    }

    #[test]
    fn an_older_media_manifest_loads_and_its_types_are_not_shown_in_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("media");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("media.wasm"), b"").unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r##"{"id":"media","type":"component","marginApi":2,"bundled":true,
            "component":{"module":"media.wasm","world":"margin:ext/media-view@0.1.0"},
            "contributes":{"fileEditors":[{"id":"viewer","label":"Media preview","selector":["*.png"]}],
              "fileTypes":[{"selector":["*.png"],"badge":{"letter":"I","color":"#8a5cd0"}},
                {"selector":["*.jpg"],"media":"sound","magic":[[{"hex":"zz"}]]}]}}"##,
        )
        .unwrap();
        let editors = load_extension(&ext).unwrap();
        let types = &editors[0].file_types;
        assert_eq!(types[0].media, None);
        assert!(types[0].magic.is_empty());
        // A media kind that is not image, video or audio is left out.
        assert_eq!(types[1].media, None);
        assert!(types[1].magic.is_empty());
        let registry = crate::editors::EditorRegistry::empty()
            .with_extensions(&[(0, std::sync::Arc::new(editors[0].clone()))]);
        assert_eq!(
            registry
                .resolve(Path::new("a.png"), Some(b"\x89PNG\r\n\x1a\n"))
                .kind,
            crate::editors::EditorKind::Unsupported
        );
    }

    #[test]
    fn media_and_magic_load_from_a_file_type() {
        use crate::editors::{MagicTest, MediaKind};
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("kinds");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("index.html"), b"<html></html>").unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r##"{"id":"kinds","type":"web","marginApi":2,"web":{"entry":"index.html"},
            "contributes":{"fileEditors":[{"id":"e","label":"E","selector":["*.kind"],"text":true}],
              "fileTypes":[
                {"selector":["*.kind"],"media":"audio",
                 "magic":[[{"offset":1,"hex":"f0","mask":"f6"}],[{"xmlRoot":"svg"}],[{"hex":"abc"}]]},
                {"selector":["*.bad"],"media":"video","magic":[[{"hex":"1"}]]},
                {"selector":["*.old"],"noEditorDetail":"No."}]}}"##,
        )
        .unwrap();
        let editors = load_extension(&ext).unwrap();
        let types = &editors[0].file_types;
        assert_eq!(types[0].media, Some(MediaKind::Audio));
        assert_eq!(
            types[0].magic,
            vec![
                vec![MagicTest::Bytes {
                    offset: 1,
                    bytes: vec![0xf0],
                    mask: Some(vec![0xf6])
                }],
                vec![MagicTest::XmlRoot("svg".into())],
            ]
        );
        // A rule with no valid alternative must not let every file through.
        assert_eq!(types[1].media, None);
        assert_eq!(types[2].no_editor_detail.as_deref(), Some("No."));
    }
}
