//! A test exporter for the core. The format id picks what it does:
//!
//! - `text`: a file with the request's format, name, themes and text.
//! - `page`: an HTML file with a script, to check the HTML policy.
//! - `read`: reads each line of the text as a path with `host.read` and reports every answer.
//! - `host`: reports the answers of `host.figure` and `host.highlight`.
//! - `print`: a page for the core to print.
//! - `trap`: traps. `hang`: never returns. `fail`: returns an error sentence.

wit_bindgen::generate!({
    path: "../../../wit",
    world: "exporter",
});

use exports::margin::ext::document_export::{File, Guest, Output, Page, Request};
use margin::ext::host;

struct Component;

impl Guest for Component {
    fn export(request: Request) -> Result<Output, String> {
        match request.format.as_str() {
            "text" => Ok(file(
                format!(
                    "format={}\nname={}\nlight={}\ndark={}\n---\n{}",
                    request.format, request.name, request.light, request.dark, request.text
                ),
                vec!["a warning".into()],
            )),
            "page" => Ok(file(
                format!(
                    "<!doctype html><html><head><title>t</title></head><body>{}<script>1</script></body></html>",
                    request.text
                ),
                vec![],
            )),
            "read" => {
                let mut out = String::new();
                for path in request.text.lines() {
                    match host::read(path) {
                        Ok(bytes) => out.push_str(&format!(
                            "{path} => ok {} {}\n",
                            bytes.len(),
                            String::from_utf8_lossy(&bytes)
                        )),
                        Err(message) => out.push_str(&format!("{path} => err {message}\n")),
                    }
                }
                Ok(file(out, vec![]))
            }
            "host" => {
                let figure = host::figure("diagram", "a --> b", false);
                let highlight = host::highlight("rust", "fn main() {}");
                Ok(file(
                    format!("figure={figure:?}\nhighlight={}\n", highlight.is_some()),
                    vec![],
                ))
            }
            "print" => Ok(Output::Print(Page {
                markup: format!("<p>{}</p>", request.text),
                warnings: vec![],
            })),
            "trap" => std::process::abort(),
            "hang" => loop {
                std::hint::spin_loop();
            },
            "fail" => Err(format!("the guest refused {:?}", request.text)),
            other => Err(format!("no format {other}")),
        }
    }
}

fn file(text: String, warnings: Vec<String>) -> Output {
    Output::File(File {
        bytes: text.into_bytes(),
        warnings,
        script_hashes: vec![],
    })
}

export!(Component);
