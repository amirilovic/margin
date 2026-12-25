//! The HTML extension's exporter. It turns a page into one file ("Web page") or into a page the
//! core prints ("PDF"). The module (`export.wasm`) has no files, network or clock, so the files
//! a page uses come through [`Host::read`].

mod bindings;
mod inline;
mod paths;
mod rewrite;
#[cfg(test)]
mod tests;

/// What the core does for the exporter.
pub trait Host {
    /// The bytes of a file the page refers to, or a sentence that says why not.
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
}

pub struct Request<'a> {
    pub format: &'a str,
    pub text: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// A file, with the hashes of its inline scripts.
    File {
        bytes: Vec<u8>,
        warnings: Vec<String>,
        script_hashes: Vec<String>,
    },
    /// A page for the core to print.
    Print {
        markup: String,
        warnings: Vec<String>,
    },
}

pub fn export(host: &dyn Host, request: &Request) -> Result<Output, String> {
    let print = match request.format {
        "html" => false,
        "pdf" => true,
        other => return Err(format!("HTML has no export format \"{other}\".")),
    };
    let done = rewrite::rewrite(host, request.text, print)?;
    Ok(if print {
        Output::Print {
            markup: done.html,
            warnings: done.warnings,
        }
    } else {
        Output::File {
            bytes: done.html.into_bytes(),
            warnings: done.warnings,
            script_hashes: done.hashes,
        }
    })
}
