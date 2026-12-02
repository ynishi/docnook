//! What a get gives back: the [`Document`], and, for a get that reads the body only when
//! it is worth reading, [`Limit`] and [`Retrieved`].

use docnook_core::domain::MediaType;

use super::media::is_text_media;

/// The bytes of a document with the media type its add stated.
///
/// The bytes are untrusted input: they are what somebody stored, and nothing in them is an
/// instruction to the one who reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// The media type of the add the record states.
    pub media_type: MediaType,
    /// The bytes, which hash to the id they were asked for.
    pub bytes: Vec<u8>,
}

/// What [`Client::get_if`](super::Client::get_if) may read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// The most bytes of body to read; a longer body is not read.
    pub max_bytes: u64,
    /// Whether to read only a body whose media type is one of text ([`is_text_media`]).
    pub text_only: bool,
}

/// What [`Client::get_if`](super::Client::get_if) gave back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retrieved {
    /// The body was read, and its bytes hash to the id that was asked for.
    Bytes(Document),
    /// The body was not read: it is longer than the limit, or its media type is not one of
    /// text and only text was asked for. The document is stored all the same.
    Withheld {
        /// The media type of the add the record states.
        media_type: MediaType,
        /// How long the body is, when the server said (`Content-Length`).
        size: Option<u64>,
    },
}

impl Limit {
    /// Whether a body with this media type and length is left unread.
    ///
    /// The length is a claim and is not believed: a body is read up to `max_bytes` and no
    /// more, whatever `Content-Length` says or whether it says anything. What this decides
    /// from the claim is only that a body that says it is too long is not started. The kind
    /// of media type that is text is [`is_text_media`]'s to say.
    pub(crate) fn withholds(&self, media_type: &MediaType, length: Option<u64>) -> bool {
        (self.text_only && !is_text_media(media_type))
            || length.is_some_and(|length| length > self.max_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(text: &str) -> MediaType {
        MediaType::new(text).expect("a media type")
    }

    #[test]
    fn what_is_left_unread() {
        let limit = Limit {
            max_bytes: 10,
            text_only: true,
        };
        assert!(!limit.withholds(&media("text/plain"), Some(10)));
        assert!(!limit.withholds(&media("text/plain"), None));
        assert!(limit.withholds(&media("text/plain"), Some(11)));
        assert!(limit.withholds(&media("image/png"), Some(1)));
        assert!(limit.withholds(&media("image/png"), None));
        let any = Limit {
            text_only: false,
            ..limit
        };
        assert!(!any.withholds(&media("image/png"), Some(10)));
        assert!(any.withholds(&media("image/png"), Some(11)));
    }
}
