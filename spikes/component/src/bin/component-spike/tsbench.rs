//! tree-sitter alone: an incremental parse and a highlight query for each keystroke, with the
//! grammar native and then loaded from a `.wasm` file. This is the cost the core's highlighter
//! pays per keystroke, without the editor around it.

use std::time::Instant;

use anyhow::{Context as _, Result};
use component_spike::stats::summarize;
use component_spike::wasm_grammar::{WasmGrammar, rust_highlights};
use serde_json::json;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator as _};

use crate::{Args, ms};

fn measure(
    label: &str,
    mut parser: Parser,
    language: Language,
    text: &str,
    keys: usize,
) -> Result<serde_json::Value> {
    let mut text = text.to_string();
    parser
        .set_language(&language)
        .context("setting the language")?;
    let t = Instant::now();
    let mut tree = parser.parse(&text, None).context("the first parse")?;
    let first_parse = ms(t.elapsed());
    let t = Instant::now();
    let query = Query::new(&language, rust_highlights()).context("the highlight query")?;
    let query_compile = ms(t.elapsed());
    let marker = "        let mut sum = 0.0;\n";
    let mut at = text
        .match_indices(marker)
        .nth(text.matches(marker).count() / 2)
        .map(|(i, m)| i + m.len())
        .context("a spot to type at")?;
    let mut column = 0usize;
    let row = text[..at].matches('\n').count();
    let script = "let value = compute(1, 2) + other[3]; // note ";
    let (mut parse, mut highlight) = (Vec::new(), Vec::new());
    let mut captures = 0usize;
    for ch in script.chars().cycle().take(keys) {
        let s = ch.to_string();
        let start = Point { row, column };
        text.insert_str(at, &s);
        tree.edit(&InputEdit {
            start_byte: at,
            old_end_byte: at,
            new_end_byte: at + s.len(),
            start_position: start,
            old_end_position: start,
            new_end_position: Point {
                row,
                column: column + s.len(),
            },
        });
        at += s.len();
        column += s.len();
        let t0 = Instant::now();
        tree = parser
            .parse(&text, Some(&tree))
            .context("an incremental parse")?;
        parse.push(ms(t0.elapsed()));
        // The captures in a window of 60 lines around the caret, the part on screen.
        let t1 = Instant::now();
        let from = text[..at]
            .rmatch_indices('\n')
            .nth(30)
            .map_or(0, |(i, _)| i);
        let to = text[at..]
            .match_indices('\n')
            .nth(30)
            .map_or(text.len(), |(i, _)| at + i);
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(from..to);
        let mut matches = cursor.captures(&query, tree.root_node(), text.as_bytes());
        let mut n = 0;
        while let Some((m, _)) = matches.next() {
            n += m.captures().len();
        }
        captures = n;
        highlight.push(ms(t1.elapsed()));
    }
    Ok(json!({
        "grammar": label,
        "language_is_wasm": language.is_wasm(),
        "first_full_parse_ms": first_parse,
        "highlight_query_compile_ms": query_compile,
        "incremental_parse_ms": summarize(&parse),
        "highlight_visible_window_ms": summarize(&highlight),
        "captures_in_window": captures,
    }))
}

pub fn run(args: &Args) -> Result<()> {
    let text = std::fs::read_to_string(args.inputs.first().context("the Rust file")?)?;
    let wasm_path = args.inputs.get(1).context("the grammar .wasm")?;
    let native = measure(
        "native",
        Parser::new(),
        tree_sitter_rust::LANGUAGE.into(),
        &text,
        args.keys,
    )?;
    let t = Instant::now();
    let bytes = std::fs::read(wasm_path)?;
    let grammar = WasmGrammar::new("rust", bytes);
    let (parser, language) = grammar.parser()?;
    let load = ms(t.elapsed());
    // A second load shows what the registry's factory costs each time it is asked for a parser.
    let t = Instant::now();
    let _second = grammar.parser()?;
    let second = ms(t.elapsed());
    let wasm = measure("wasm", parser, language, &text, args.keys)?;
    let out = json!({
        "scenario": "ts-bench",
        "bytes": text.len(),
        "lines": text.lines().count(),
        "grammar_wasm_bytes": std::fs::metadata(wasm_path)?.len(),
        "wasm_first_load_ms": load,
        "wasm_second_load_ms": second,
        "native": native,
        "wasm": wasm,
    });
    let text = serde_json::to_string_pretty(&out)?;
    println!("{text}");
    if let Some(path) = &args.out {
        std::fs::write(path, text)?;
    }
    Ok(())
}
