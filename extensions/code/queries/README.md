# Query sources

The queries are copies of what gpui-component 1.1.0 configures for each language, so highlighting does not change when the grammars move out of the core.

- `rust/*`, `typescript/highlights.scm`, `typescript/injections.scm` (gpui-component's JavaScript injections), `markdown/*`, `markdown_inline/highlights.scm`: gpui-component 1.1.0, `src/highlighter/languages/`. License Apache-2.0.
- `toml/highlights.scm`: tree-sitter-toml-ng 0.7.0, `queries/highlights.scm`. License MIT.
- `python/highlights.scm`: tree-sitter-python 0.23.6, `queries/highlights.scm`. License MIT.
- `bash/highlights.scm`: tree-sitter-bash 0.23.3, `queries/highlights.scm`. License MIT.
- `typescript/locals.scm` and `tsx/locals.scm`: tree-sitter-typescript 0.23.2, `queries/locals.scm`. License MIT.
- `tsx/highlights.scm`: `typescript/highlights.scm`, a newline, then tree-sitter-javascript 0.23.1 `queries/highlights-jsx.scm`, concatenated and committed as is (gpui-component builds the same string at run time). `tsx/injections.scm` is gpui-component's JavaScript injections.

JSON has no queries here. The core's highlighter has JSON built in.
