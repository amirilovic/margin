//! A tree-sitter grammar shipped as a `.wasm` file, loaded through tree-sitter's own wasmtime
//! store and registered with gpui-component's highlighter through its parser factory. The core's
//! text editor then highlights a language it has no native grammar for.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result};
use gpui_component::highlighter::{GrammarConfig, LanguageRegistry};
use tree_sitter::wasmtime::Engine;
use tree_sitter::{Language, Parser, WasmStore};

/// A grammar's wasm module, and the engine that runs it.
/// How many parsers the registry's factory has made, for the report.
pub static PARSERS_MADE: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone)]
pub struct WasmGrammar {
    engine: Engine,
    /// The grammar's own name, as the module exports it (`rust`).
    name: Arc<str>,
    bytes: Arc<[u8]>,
}

impl WasmGrammar {
    pub fn new(name: &str, bytes: Vec<u8>) -> Self {
        Self {
            engine: Engine::default(),
            name: name.into(),
            bytes: bytes.into(),
        }
    }

    /// A parser with the grammar loaded in its own store, and the grammar's language.
    pub fn parser(&self) -> Result<(Parser, Language)> {
        PARSERS_MADE.fetch_add(1, Ordering::Relaxed);
        let mut store = WasmStore::new(&self.engine).context("creating the wasm store")?;
        let language = store
            .load_language(&self.name, &self.bytes)
            .context("loading the wasm grammar")?;
        let mut parser = Parser::new();
        parser
            .set_wasm_store(store)
            .context("giving the parser its store")?;
        Ok((parser, language))
    }

    /// Registers the grammar as language `language`, with its highlight queries.
    pub fn register(&self, language: &str, highlights: &str) {
        let grammar = self.clone();
        let registry = LanguageRegistry::singleton();
        registry.register(
            language,
            &GrammarConfig {
                name: language.to_string().into(),
                language: None,
                injection_languages: Vec::new(),
                highlights: highlights.to_string().into(),
                injections: Default::default(),
                locals: Default::default(),
            },
        );
        registry.register_parser_factory(language, Arc::new(move || grammar.parser()));
    }
}

/// The Rust grammar's highlight queries, from the grammar crate.
pub fn rust_highlights() -> &'static str {
    tree_sitter_rust::HIGHLIGHTS_QUERY
}
