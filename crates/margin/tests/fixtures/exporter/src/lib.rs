//! A test exporter for the core. The format id picks what it does:
//!
//! - `text`: a file with the request's format, name, themes and text.
//! - `page`: an HTML file with a script, to check the HTML policy.
//! - `read`: reads each line of the text as a path with `host.read` and reports every answer.
//! - `host`: reads each line of the text as a call and reports every answer. `figure <lang>
//!   <light|dark> <source>` calls `host.figure`, and `highlight <lang> <code>` calls
//!   `host.highlight`. In both, `\n` in the source or code stands for a line break.
//! - `print`: a page for the core to print, `<p>text</p>`.
//! - `printed`: the text itself as the page to print, with one warning.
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
                let mut out = String::new();
                for line in request.text.lines() {
                    let mut parts = line.splitn(2, ' ');
                    let call = parts.next().unwrap_or_default();
                    let rest = parts.next().unwrap_or_default();
                    match call {
                        "figure" => {
                            let mut parts = rest.splitn(3, ' ');
                            let lang = parts.next().unwrap_or_default();
                            let dark = parts.next() == Some("dark");
                            let source = parts.next().unwrap_or_default().replace("\\n", "\n");
                            match host::figure(lang, &source, dark) {
                                Ok(svg) => out.push_str(&format!("figure ok {svg}\n")),
                                Err(message) => out.push_str(&format!("figure err {message}\n")),
                            }
                        }
                        "highlight" => {
                            let mut parts = rest.splitn(2, ' ');
                            let lang = parts.next().unwrap_or_default();
                            let code = parts.next().unwrap_or_default().replace("\\n", "\n");
                            match host::highlight(lang, &code) {
                                Some(captures) => {
                                    let list: Vec<String> = captures
                                        .iter()
                                        .map(|c| format!("{}:{}..{}", c.name, c.start, c.end))
                                        .collect();
                                    out.push_str(&format!("highlight some {}\n", list.join(" ")));
                                }
                                None => out.push_str("highlight none\n"),
                            }
                        }
                        other => out.push_str(&format!("unknown call {other}\n")),
                    }
                }
                Ok(file(out, vec![]))
            }
            "print" => Ok(Output::Print(Page {
                markup: format!("<p>{}</p>", request.text),
                warnings: vec![],
            })),
            "printed" => Ok(Output::Print(Page {
                markup: request.text,
                warnings: vec!["a printed warning".to_string()],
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
