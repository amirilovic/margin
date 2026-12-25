//! A figure module for the core's tests. It draws no diagram: its SVG holds the source, the
//! theme's `dark` flag and the width the core measured for the source, so a test can see what
//! the core passed. A source with `bad` in it is rejected with a message, and one with `slow`
//! never returns.

wit_bindgen::generate!({
    path: "../../../wit",
    world: "figure",
});

use exports::margin::ext::diagram::Guest;
use margin::ext::metrics;

struct Component;

impl Guest for Component {
    fn render(source: String, theme: String) -> Result<String, String> {
        if source.contains("slow") {
            loop {
                std::hint::spin_loop();
            }
        }
        if source.contains("bad") {
            return Err("line 1: unexpected token `bad`".into());
        }
        let dark = theme.contains("\"dark\":true");
        let width = metrics::measure(&source, "sans-serif", 12., "400", "normal");
        Ok(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" data-dark=\"{dark}\" data-width=\"{width:?}\"><text>{source}</text></svg>"
        ))
    }
}

export!(Component);
