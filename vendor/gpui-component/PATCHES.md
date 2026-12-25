# Patches to gpui-component 1.1.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. The patches are in pure Rust and not tied to a platform, so the Windows build is unaffected.

A grammar that an extension contributes is a WebAssembly module, and making a tree-sitter parser for it compiles the module, which takes 25 to 55 ms. Upstream makes a parser, or a compiled highlight query, for each injected language on every edit and drops it afterwards. In a Markdown file that is the `markdown_inline` grammar plus every fence language, and it was about 95% of the time between a key press and the next frame (33 ms for a 2,000-line file).

- `src/highlighter/registry.rs`. `LanguageRegistry::grammar` keeps the `Language` it returns per language name, until the next registration (`generation()` changes).
- `src/highlighter/highlighter.rs`. `ParserMap` replaces the `HashMap<SharedString, Option<Parser>>` that holds the parsers of one edit. It takes a parser from a pool and gives it back, reset, when it is dropped. The pool keeps at most two parsers per language. An entry from before the latest registration is dropped when it is next looked up or returned to. A `ParserMap` remembers the registry generation at the start of the edit and returns its parsers under that generation, so a registration in the middle of an edit cannot leave a stale parser in the pool. `get_or_init_parser` takes from the pool before it calls the factory.
- `src/highlighter/highlighter.rs`. `resolve_injection_language` keeps the compiled highlight query of an injected language in a process-wide cache, until the next registration, besides the per-edit cache it had.
- `src/highlighter/registry.rs`. The grammar cache takes its lock without `unwrap`, so a poisoned lock skips the cache instead of panicking.
