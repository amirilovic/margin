#!/usr/bin/env python3
"""Generates the spike's large inputs into a folder (not committed).

  gen-inputs.py <out-dir>

  large.md   about 1 MB: headings, paragraphs with inline styles and links, lists (nested, task),
             quotes, tables, code fences and a few Mermaid blocks.
  large.rs   about 20,000 lines of Rust: structs, impls, enums, tests and comments.
"""
import random
import sys
from pathlib import Path

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
rng = random.Random(42)
WORDS = ("margin editor extension block render change document guest host table list "
         "paragraph diagram frame cursor syntax theme token range buffer decoration view "
         "agent chat history undo file format select scroll layout measure").split()


def sentence(n=12):
    words = [rng.choice(WORDS) for _ in range(n)]
    for i in range(len(words)):
        r = rng.random()
        if r < 0.05:
            words[i] = f"**{words[i]}**"
        elif r < 0.10:
            words[i] = f"*{words[i]}*"
        elif r < 0.14:
            words[i] = f"`{words[i]}()`"
        elif r < 0.17:
            words[i] = f"[{words[i]}](https://example.com/{words[i]})"
    return " ".join(words).capitalize() + "."


def paragraph():
    return " ".join(sentence(rng.randint(8, 18)) for _ in range(rng.randint(2, 5)))


MERMAID = [
    "graph TD\n  A[Open file] --> B{Extension?}\n  B -->|yes| C[Component]\n  B -->|no| D[Plain text]\n  C --> E[Blocks]\n  D --> E",
    "sequenceDiagram\n  participant Core\n  participant Guest\n  Core->>Guest: edit(change)\n  Guest-->>Core: splice\n  Core->>Core: draw",
    "flowchart LR\n  A[Keystroke] --> B[Core applies]\n  B --> C[Frame]\n  B --> D[Guest]\n  D --> E[Decorations]",
]

md = []
size = 0
section = 0
while size < 1_000_000:
    section += 1
    block = [f"# Section {section}: {sentence(4)}", ""]
    for sub in range(rng.randint(2, 4)):
        block += [f"## {sentence(5)}", ""]
        for _ in range(rng.randint(2, 4)):
            block += [paragraph(), ""]
            r = rng.random()
            if r < 0.30:
                block += [f"- {sentence(6)}", f"- {sentence(6)}", f"  - {sentence(5)}",
                          f"- [ ] {sentence(4)}", f"- [x] {sentence(4)}", ""]
            elif r < 0.45:
                block += [f"1. {sentence(5)}", f"2. {sentence(5)}", f"3. {sentence(5)}", ""]
            elif r < 0.55:
                block += [f"> {sentence(10)}", ""]
            elif r < 0.68:
                block += ["| Name | Kind | Size |", "|---|:---:|---:|"]
                block += [f"| {rng.choice(WORDS)} | {rng.choice(WORDS)} | {rng.randint(1, 999)} |"
                          for _ in range(rng.randint(3, 6))] + [""]
            elif r < 0.80:
                block += ["```rust", "fn main() {", f'    println!("{sentence(3)}");', "}", "```", ""]
        if rng.random() < 0.08:
            block += ["```mermaid", rng.choice(MERMAID), "```", ""]
    text = "\n".join(block) + "\n"
    md.append(text)
    size += len(text)
(out / "large.md").write_text("".join(md))

rs = ["//! Generated input for the component spike.", ""]
n = 0
while len(rs) < 20_000:
    n += 1
    name = f"Item{n}"
    rs += [
        f"/// {sentence(8)}",
        "#[derive(Clone, Debug, PartialEq)]",
        f"pub struct {name} {{",
        "    pub id: u64,",
        "    pub name: String,",
        "    pub values: Vec<f64>,",
        "}",
        "",
        f"impl {name} {{",
        "    pub fn new(id: u64, name: &str) -> Self {",
        "        Self { id, name: name.to_string(), values: Vec::new() }",
        "    }",
        "",
        "    pub fn total(&self) -> f64 {",
        "        let mut sum = 0.0;",
        "        for value in &self.values {",
        "            if *value > 0.0 {",
        "                sum += value;",
        "            } else {",
        "                sum -= 1.0; // negative values count against the total",
        "            }",
        "        }",
        "        sum",
        "    }",
        "",
        "    pub fn describe(&self) -> String {",
        '        format!("{}: {} values, total {:.2}", self.name, self.values.len(), self.total())',
        "    }",
        "}",
        "",
        f"pub enum {name}Kind {{",
        "    Empty,",
        "    One(u64),",
        "    Many { first: u64, rest: Vec<u64> },",
        "}",
        "",
        "#[cfg(test)]",
        "mod tests_" + str(n) + " {",
        "    use super::*;",
        "",
        "    #[test]",
        "    fn totals_positive_values() {",
        f'        let mut item = {name}::new(1, "a");',
        "        item.values.push(2.5);",
        "        assert_eq!(item.total(), 2.5);",
        "    }",
        "}",
        "",
    ]
(out / "large.rs").write_text("\n".join(rs) + "\n")
print(f"large.md {(out / 'large.md').stat().st_size} bytes, large.rs {len(rs)} lines")
