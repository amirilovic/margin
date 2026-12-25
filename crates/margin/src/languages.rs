//! Languages that extensions contribute: a tree-sitter grammar compiled to WebAssembly with its
//! queries (`contributes.languages`, `designs/EXTENSIONS.md`).
//!
//! The core registers each grammar with gpui-component's highlighter through a parser factory.
//! The grammar loads the first time a tab for that language needs a parser. Highlighting stays
//! in the text component, so the core draws a keystroke at once and the colours follow. A
//! grammar that fails to load leaves the tab as plain text.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result};
use gpui::{App, SharedString};
use gpui_component::highlighter::{GrammarConfig, LanguageRegistry};
use tree_sitter::wasmtime::Engine;
use tree_sitter::{Language, Parser, WasmStore};

use crate::extensions::ExtensionHost;
use crate::extensions::manifest;

/// One engine for every grammar's lexer module.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(Engine::default)
}

/// A grammar's module and the name it exports (`rust` for `tree_sitter_rust`).
#[derive(Clone)]
pub struct WasmGrammar {
    name: Arc<str>,
    bytes: Arc<[u8]>,
}

impl WasmGrammar {
    pub fn new(name: &str, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            bytes: bytes.into(),
        }
    }

    pub fn read(name: &str, path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self::new(name, bytes))
    }

    /// A parser with the grammar loaded in a store of its own, and the grammar's language.
    pub fn parser(&self) -> Result<(Parser, Language)> {
        let mut store = WasmStore::new(engine()).context("creating the wasm store")?;
        let language = store
            .load_language(&self.name, &self.bytes)
            .with_context(|| format!("loading the {} grammar", self.name))?;
        let mut parser = Parser::new();
        parser
            .set_wasm_store(store)
            .context("giving the parser its store")?;
        Ok((parser, language))
    }
}

/// The text of a query file, or nothing when the manifest names none or it cannot be read.
fn query(path: Option<&Path>) -> String {
    path.and_then(|p| {
        std::fs::read_to_string(p)
            .map_err(|e| log::warn!("cannot read the query {}: {e}", p.display()))
            .ok()
    })
    .unwrap_or_default()
}

/// Registers `language` with the highlighter. A language with no grammar is one the core's
/// highlighter has built in (JSON), and needs nothing here.
pub fn register(language: &manifest::Language) -> Result<()> {
    let Some(grammar) = &language.grammar else {
        return Ok(());
    };
    let wasm = WasmGrammar::read(&language.id, grammar)?;
    let registry = LanguageRegistry::singleton();
    registry.register(
        &language.id,
        &GrammarConfig {
            name: language.id.clone().into(),
            language: None,
            injection_languages: language
                .injects
                .iter()
                .map(|id| SharedString::from(id.clone()))
                .collect(),
            highlights: query(language.highlights.as_deref()).into(),
            injections: query(language.injections.as_deref()).into(),
            locals: query(language.locals.as_deref()).into(),
        },
    );
    registry.register_parser_factory(&language.id, Arc::new(move || wasm.parser()));
    Ok(())
}

/// What a fence may call a language: its id, its aliases and its file extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    id: String,
    aliases: Vec<String>,
    extensions: Vec<String>,
}

impl Names {
    pub fn new(id: &str, aliases: &[&str], extensions: &[&str]) -> Self {
        Self {
            id: id.to_string(),
            aliases: aliases.iter().map(|a| a.to_ascii_lowercase()).collect(),
            extensions: extensions.iter().map(|e| e.to_ascii_lowercase()).collect(),
        }
    }
}

struct LanguageNames(Vec<Names>);

impl gpui::Global for LanguageNames {}

/// The id of the language a name in a fenced code block's info string means: a language id,
/// else an alias, else a file extension (`rs`, `sh`). Case does not matter. `None` when no
/// loaded extension contributes the language.
pub fn resolve(name: &str, cx: &App) -> Option<String> {
    resolve_in(&cx.try_global::<LanguageNames>()?.0, name)
}

/// [`resolve`] against a table taken earlier with [`names`], for a thread with no `App`.
pub fn resolve_in(table: &[Names], name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    let by =
        |matches: &dyn Fn(&Names) -> bool| table.iter().find(|n| matches(n)).map(|n| n.id.clone());
    by(&|n| n.id.eq_ignore_ascii_case(&name))
        .or_else(|| by(&|n| n.aliases.contains(&name)))
        .or_else(|| by(&|n| n.extensions.contains(&name)))
}

/// The languages known now, to resolve names with [`resolve_in`] on another thread.
pub fn names(cx: &App) -> Vec<Names> {
    cx.try_global::<LanguageNames>()
        .map(|table| table.0.clone())
        .unwrap_or_default()
}

/// Registers the languages of every loaded extension. For a language more than one extension
/// contributes, the first one loaded wins (the highest version). Call it again after an
/// extension is installed, updated or removed.
pub fn sync(cx: &mut App) {
    let mut seen = HashSet::new();
    let mut table = Vec::new();
    for (_, editor) in ExtensionHost::editors(cx) {
        for language in &editor.languages {
            if !seen.insert(language.id.clone()) {
                continue;
            }
            table.push(Names {
                id: language.id.clone(),
                aliases: language.aliases.clone(),
                extensions: language.extensions.clone(),
            });
            if let Err(err) = register(language) {
                log::warn!("language {} of {}: {err:#}", language.id, editor.extension);
            }
        }
    }
    cx.set_global(LanguageNames(table));
}

/// A language id as a `&'static str`, which [`crate::editors::TextKind`] holds. Each id is kept
/// for the life of the process, and there are only as many as extensions contribute.
pub fn intern(id: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = names.iter().find(|n| **n == id) {
        return found;
    }
    let leaked: &'static str = Box::leak(id.to_string().into_boxed_str());
    names.push(leaked);
    leaked
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use gpui::TestAppContext;

    use super::resolve;
    use crate::extensions::init_fixtures;

    /// Every name a fence used for a language before the lists moved into manifests, with the
    /// language it highlighted as.
    #[gpui::test]
    fn a_fence_names_a_language_by_id_alias_or_extension(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&["code", "html", "markdown"], cx));
        let table = [
            ("rust", "rust"),
            ("rs", "rust"),
            ("RS", "rust"),
            ("toml", "toml"),
            ("json", "json"),
            ("jsonc", "json"),
            ("javascript", "javascript"),
            ("js", "javascript"),
            ("jsx", "javascript"),
            ("mjs", "javascript"),
            ("typescript", "typescript"),
            ("ts", "typescript"),
            ("tsx", "tsx"),
            ("python", "python"),
            ("py", "python"),
            ("bash", "bash"),
            ("sh", "bash"),
            ("shell", "bash"),
            ("zsh", "bash"),
            ("console", "bash"),
            ("markdown", "markdown"),
            ("md", "markdown"),
        ];
        for (name, language) in table {
            let found = cx.update(|cx| resolve(name, cx));
            assert_eq!(found.as_deref(), Some(language), "{name}");
        }
        for name in ["", "klingon", "mermaid"] {
            assert_eq!(cx.update(|cx| resolve(name, cx)), None, "{name}");
        }
    }

    #[gpui::test]
    fn no_language_is_known_before_an_extension_loads(cx: &mut TestAppContext) {
        assert_eq!(cx.update(|cx| resolve("rust", cx)), None);
    }

    /// Every grammar is an extension's, so the core's manifest lists no `tree-sitter-<language>`
    /// feature or dependency. The highlighter's own JSON grammar comes with gpui-component's
    /// `tree-sitter` feature and is not listed here.
    #[test]
    fn the_core_names_no_grammar() {
        let manifest = include_str!("../Cargo.toml");
        let lines: Vec<&str> = manifest
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with('#'))
            .filter(|l| l.contains("tree-sitter-"))
            .collect();
        assert!(lines.is_empty(), "grammar left in Cargo.toml: {lines:?}");
    }
}
