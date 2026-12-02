//! Whether a document's bytes are text: [`is_text_media`] decides it for a media type,
//! and [`classify`] decides it for bytes, with the media type and the bytes themselves.

use docnook_core::domain::MediaType;

/// Whether a media type is one of text: `text/*`, and the types of JSON and XML
/// (`application/json`, `application/xml`, and any `+json` or `+xml` type).
///
/// This is the one place that says which media types are text. [`classify`] and
/// [`Client::get_if`](super::Client::get_if) both ask it, and nothing else in the crate
/// compares a media type with a list.
#[must_use]
pub fn is_text_media(media_type: &MediaType) -> bool {
    let text = media_type.as_str();
    // A `MediaType` has exactly one `/`, so the other arm is not reached.
    let (kind, subtype) = match text.split_once('/') {
        Some(parts) => parts,
        None => (text, ""),
    };
    kind == "text"
        || subtype == "json"
        || subtype == "xml"
        || subtype.ends_with("+json")
        || subtype.ends_with("+xml")
}

/// A document's bytes, told as text or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body<'a> {
    /// The media type is one of text and the bytes are UTF-8.
    Text(&'a str),
    /// Anything else, as the bytes it is.
    Binary(&'a [u8]),
}

/// Whether the bytes of a document are text: [`Body::Text`] only when [`is_text_media`]
/// says the media type is one of text and the bytes are valid UTF-8, [`Body::Binary`]
/// otherwise. A command that writes to a terminal and a tool that returns the body as text
/// decide by this.
#[must_use]
pub fn classify<'a>(media_type: &MediaType, bytes: &'a [u8]) -> Body<'a> {
    if is_text_media(media_type)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        Body::Text(text)
    } else {
        Body::Binary(bytes)
    }
}
