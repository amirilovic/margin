//! The WebAssembly side: the `exporter` world over [`crate::export`].

#[cfg(target_arch = "wasm32")]
mod exporter {
    wit_bindgen::generate!({ path: "../../crates/margin/wit", world: "exporter" });

    use exports::margin::ext::document_export as wit;
    use margin::ext::host;

    use crate::{Output, Request, export};

    struct Component;

    /// The core's `host` import, as the exporter's [`crate::Host`].
    struct Core;

    impl crate::Host for Core {
        fn read(&self, path: &str) -> Result<Vec<u8>, String> {
            host::read(path)
        }
    }

    impl wit::Guest for Component {
        fn export(request: wit::Request) -> Result<wit::Output, String> {
            let done = export(
                &Core,
                &Request {
                    format: &request.format,
                    text: &request.text,
                },
            )?;
            Ok(match done {
                Output::File {
                    bytes,
                    warnings,
                    script_hashes,
                } => wit::Output::File(wit::File {
                    bytes,
                    warnings,
                    script_hashes,
                }),
                Output::Print { markup, warnings } => {
                    wit::Output::Print(wit::Page { markup, warnings })
                }
            })
        }
    }

    export!(Component);
}
