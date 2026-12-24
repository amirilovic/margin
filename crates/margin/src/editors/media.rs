//! The media kinds, and the matcher of a file type's `magic` rule. Which types are media, and
//! what their first bytes look like, come from the media extension's manifest.

/// What a media preview shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
        }
    }

    /// The kind a manifest's `media` field names.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "image" => Some(MediaKind::Image),
            "video" => Some(MediaKind::Video),
            "audio" => Some(MediaKind::Audio),
            _ => None,
        }
    }
}

/// One test of a file type's `magic` rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MagicTest {
    /// The bytes at `offset` equal `bytes`, each ANDed with the matching byte of `mask` first
    /// when there is one. `mask` has the length of `bytes`.
    Bytes {
        offset: usize,
        bytes: Vec<u8>,
        mask: Option<Vec<u8>>,
    },
    /// The file is XML whose first element is `<name`, after an optional declaration, comments
    /// and a doctype.
    XmlRoot(String),
}

impl MagicTest {
    fn passes(&self, head: &[u8]) -> bool {
        match self {
            MagicTest::Bytes {
                offset,
                bytes,
                mask,
            } => {
                let Some(end) = offset.checked_add(bytes.len()) else {
                    return false;
                };
                let Some(found) = head.get(*offset..end) else {
                    return false;
                };
                match mask {
                    Some(mask) => found
                        .iter()
                        .zip(mask)
                        .zip(bytes)
                        .all(|((found, mask), want)| found & mask == *want),
                    None => found == bytes.as_slice(),
                }
            }
            MagicTest::XmlRoot(name) => xml_root_is(head, name),
        }
    }
}

/// Whether `head`, the first bytes of a file, passes `alternatives`: every test of at least one
/// alternative holds. No alternatives means no rule, which every head passes.
pub fn magic_matches(alternatives: &[Vec<MagicTest>], head: &[u8]) -> bool {
    alternatives.is_empty()
        || alternatives
            .iter()
            .any(|tests| tests.iter().all(|test| test.passes(head)))
}

/// Whether the first element of the XML in `head` is `<root`, after an optional declaration, comments and a
/// doctype.
fn xml_root_is(head: &[u8], root: &str) -> bool {
    let Ok(text) = std::str::from_utf8(head).or_else(|err| {
        // The head may end inside a character.
        std::str::from_utf8(&head[..err.valid_up_to()])
    }) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = after[end + 2..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = after[end + 3..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!") {
            let Some(end) = after.find('>') else {
                return false;
            };
            rest = after[end + 1..].trim_start();
        } else {
            return rest
                .strip_prefix('<')
                .is_some_and(|after| after.starts_with(root));
        }
    }
}
