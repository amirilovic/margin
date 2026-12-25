//! The WebAssembly side: the `exporter` world over [`crate::export`].

wit_bindgen::generate!({ path: "../../crates/margin/wit", world: "exporter" });

use exports::margin::ext::document_export as wit;
use margin::ext::host;

use crate::export::{self, Capture, Output};

struct Component;

/// The core's `host` import, as the exporter's [`export::Host`].
struct Core;

impl export::Host for Core {
    fn highlight(&self, lang: &str, code: &str) -> Option<Vec<Capture>> {
        host::highlight(lang, code).map(|captures| {
            captures
                .into_iter()
                .map(|c| Capture {
                    start: c.start as usize,
                    end: c.end as usize,
                    name: c.name,
                })
                .collect()
        })
    }
}

impl wit::Guest for Component {
    fn export(request: wit::Request) -> Result<wit::Output, String> {
        let done = export::export(
            &Core,
            &export::Request {
                format: &request.format,
                text: &request.text,
                name: &request.name,
                light: &request.light,
                dark: &request.dark,
            },
        )?;
        Ok(match done {
            Output::Page { markup } => wit::Output::File(wit::File {
                bytes: markup.into_bytes(),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
            }),
            Output::Print { markup } => wit::Output::Print(wit::Page {
                markup,
                warnings: Vec::new(),
            }),
        })
    }
}

export!(Component);
