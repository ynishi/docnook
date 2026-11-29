//! The values an entry carries. Each is a newtype that checks its input once,
//! at construction, so a value that exists satisfies its rules.
//!
//! A constructor that checks several rules runs them in the order empty,
//! length, characters, shape. Lengths are counted in bytes.

use super::error::{ValueError, ValueName};

/// Empty, then length, then characters: the shared first three checks.
fn check_text(
    what: ValueName,
    text: &str,
    max: usize,
    allowed: impl Fn(char) -> bool,
) -> Result<(), ValueError> {
    if text.is_empty() {
        return Err(ValueError::Empty { what });
    }
    if text.len() > max {
        return Err(ValueError::TooLong {
            what,
            max,
            found: text.len(),
        });
    }
    if let Some((at, _)) = text.char_indices().find(|&(_, c)| !allowed(c)) {
        return Err(ValueError::Forbidden { what, at });
    }
    Ok(())
}

/// A point in time, as the writer's clock read it.
///
/// Milliseconds since the Unix epoch, UTC. The domain never reads a clock:
/// every timestamp is handed in, and so carries no text form.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

impl Timestamp {
    /// Wraps milliseconds since the Unix epoch.
    #[must_use]
    pub fn from_unix_millis(millis: i64) -> Self {
        Self(millis)
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub fn unix_millis(&self) -> i64 {
        self.0
    }
}

/// The name a writer is recorded under: 1 to 64 bytes of `A-Z a-z 0-9 . _ -`.
///
/// Part of an entry's place in the total order, so it is kept to a plain
/// alphabet that compares the same everywhere.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Actor(String);

impl Actor {
    const MAX: usize = 64;

    /// Checks `text` against the rules of an actor name.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty, over 64 bytes, or holds a
    /// character outside `A-Z a-z 0-9 . _ -`.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::Actor, text, Self::MAX, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
        })?;
        Ok(Self(text.to_owned()))
    }

    /// The name as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_uri_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '-' | '.'
                | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '['
                | ']'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
        )
}

fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// A URI kept exactly as it was given, for links.
///
/// Checked at the level of characters only: ASCII, a scheme
/// (`ALPHA *(ALPHA / DIGIT / "+" / "-" / ".")`), a `:`, at least one character
/// after it, only letters, digits and ``- . _ ~ : / ? # [ ] @ ! $ & ' ( ) * + , ; =``
/// plus `%` followed by two hex digits (the unreserved and reserved characters
/// and the percent-encoding of RFC 3986), and at most 2048 bytes. The grammar
/// of the authority and of the path is not read. The text is never normalised: a scheme in capitals
/// or `%7E` for `~` stays as written, and so two URIs that differ only in such
/// a way are different values, and different links.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uri(String);

impl Uri {
    const MAX: usize = 2048;

    /// Checks `text` against the rules of a URI.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty, over 2048 bytes, holds a
    /// character a URI may not hold, or is not shaped `scheme:rest` with
    /// well-formed `%` escapes.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::Uri, text, Self::MAX, is_uri_char)?;
        let what = ValueName::Uri;
        let Some((scheme, rest)) = text.split_once(':') else {
            return Err(ValueError::Malformed {
                what,
                expected: "a scheme followed by `:`",
            });
        };
        let mut scheme_chars = scheme.chars();
        let scheme_ok = scheme_chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme_chars.all(is_scheme_char);
        if !scheme_ok {
            return Err(ValueError::Malformed {
                what,
                expected: "a scheme that starts with a letter and holds letters, digits, `+`, `-` and `.`",
            });
        }
        if rest.is_empty() {
            return Err(ValueError::Malformed {
                what,
                expected: "at least one character after the `:`",
            });
        }
        let bytes = text.as_bytes();
        let bad_escape = bytes.iter().enumerate().any(|(i, &b)| {
            b == b'%'
                && !matches!(
                    (bytes.get(i + 1), bytes.get(i + 2)),
                    (Some(h), Some(l)) if h.is_ascii_hexdigit() && l.is_ascii_hexdigit()
                )
        });
        if bad_escape {
            return Err(ValueError::Malformed {
                what,
                expected: "`%` followed by two hex digits",
            });
        }
        Ok(Self(text.to_owned()))
    }

    /// The text as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The URL a document was fetched from, kept exactly as it was given.
///
/// A [`Uri`] whose scheme is `http` or `https` (compared without regard to
/// case), followed by `//` and a host that is not empty. The host is read from
/// the authority: the text after `//` up to the first `/`, `?` or `#`, taken
/// after its last `@`; if that starts with `[`, the host runs to the next `]`
/// (a missing `]`, or nothing between the brackets, is refused) and whatever
/// follows the `]` is not read; otherwise it is the text before the first `:`.
/// This is a check at the level of characters, not a URL parser. The text is
/// never rewritten, because the recorded origin is a fact about what was
/// fetched.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FetchedUrl(Uri);

impl FetchedUrl {
    /// Checks `text` against the rules of a [`Uri`] and then of a fetched URL.
    ///
    /// # Errors
    ///
    /// [`ValueError`] with `what` [`ValueName::Uri`] when the text breaks a
    /// rule of [`Uri`], and with [`ValueName::FetchedUrl`] when it is a URI but
    /// not an `http` or `https` URL with a host.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        let uri = Uri::new(text)?;
        let what = ValueName::FetchedUrl;
        let Some((scheme, rest)) = text.split_once(':') else {
            return Err(ValueError::Malformed {
                what,
                expected: "scheme `http` or `https`",
            });
        };
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
            return Err(ValueError::Malformed {
                what,
                expected: "scheme `http` or `https`",
            });
        }
        let Some(after_slashes) = rest.strip_prefix("//") else {
            return Err(ValueError::Malformed {
                what,
                expected: "`//` after the scheme",
            });
        };
        let authority = after_slashes
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        let host_part = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let host_ok = match host_part.strip_prefix('[') {
            Some(inside) => match inside.find(']') {
                Some(end) => end > 0,
                None => {
                    return Err(ValueError::Malformed {
                        what,
                        expected: "a `]` that closes the `[` of the host",
                    });
                }
            },
            None => {
                let host = host_part.split_once(':').map_or(host_part, |(h, _)| h);
                !host.is_empty()
            }
        };
        if !host_ok {
            return Err(ValueError::Malformed {
                what,
                expected: "a host that is not empty",
            });
        }
        Ok(Self(uri))
    }

    /// The URL as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A media type of the form `type/subtype`, kept in lowercase.
///
/// Both parts are tokens (letters, digits and ``! # $ % & ' * + - . ^ _ ` | ~``,
/// the token characters of RFC 9110), there are no parameters, and the whole
/// is at most 127 bytes. A media type does not distinguish case, so the one
/// spelling kept is lowercase; as a result two additions that differ only in the case of
/// the media type are equal. (A recorded URL is different: it is a fact about
/// what was fetched, and is never rewritten.)
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MediaType(String);

impl MediaType {
    const MAX: usize = 127;

    /// Checks `text` against the rules of a media type and lowercases it.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty, over 127 bytes, holds a
    /// character that is neither a token character nor `/`, or is not exactly
    /// `type/subtype`.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::MediaType, text, Self::MAX, |c| {
            c == '/' || is_token_char(c)
        })?;
        let mut parts = text.split('/');
        let well_formed = matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some(t), Some(s), None) if !t.is_empty() && !s.is_empty()
        );
        if !well_formed {
            return Err(ValueError::Malformed {
                what: ValueName::MediaType,
                expected: "`type/subtype` with one `/` and no parameters",
            });
        }
        Ok(Self(text.to_ascii_lowercase()))
    }

    /// The media type, in lowercase.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The characters a media type token may hold.
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '!' | '#'
                | '$'
                | '%'
                | '&'
                | '\''
                | '*'
                | '+'
                | '-'
                | '.'
                | '^'
                | '_'
                | '`'
                | '|'
                | '~'
        )
}

/// The file name a document had when it was added: 1 to 255 bytes, with no
/// `/`, `\`, NUL or other control character.
///
/// A record of what the file was called, never a path to open: it is not
/// resolved against anything.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileName(String);

impl FileName {
    const MAX: usize = 255;

    /// Checks `text` against the rules of a file name.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty, over 255 bytes, or holds `/`,
    /// `\` or a control character.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::FileName, text, Self::MAX, |c| {
            !(c == '/' || c == '\\' || c.is_control())
        })?;
        Ok(Self(text.to_owned()))
    }

    /// The name as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A size in bytes. Any `u64` is a size.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ByteSize(u64);

impl ByteSize {
    /// Wraps a number of bytes.
    #[must_use]
    pub fn new(bytes: u64) -> Self {
        Self(bytes)
    }

    /// The number of bytes.
    #[must_use]
    pub fn get(&self) -> u64 {
        self.0
    }
}

/// The tool that made a derived document: a name and a version.
///
/// Each is 1 to 128 bytes with no control character.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tool {
    name: String,
    version: String,
}

impl Tool {
    const MAX: usize = 128;

    /// Checks the name, then the version.
    ///
    /// # Errors
    ///
    /// [`ValueError`] with `what` [`ValueName::ToolName`] or
    /// [`ValueName::ToolVersion`] when that part is empty, over 128 bytes, or
    /// holds a control character.
    pub fn new(name: &str, version: &str) -> Result<Self, ValueError> {
        let allowed = |c: char| !c.is_control();
        check_text(ValueName::ToolName, name, Self::MAX, allowed)?;
        check_text(ValueName::ToolVersion, version, Self::MAX, allowed)?;
        Ok(Self {
            name: name.to_owned(),
            version: version.to_owned(),
        })
    }

    /// The tool's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The tool's version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }
}

/// Why a document's bytes were removed: 1 to 1024 bytes of text.
///
/// A line break (`\n`) is allowed; every other control character, including
/// `\r` and tab, is refused so a reason prints the same everywhere.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Reason(String);

impl Reason {
    const MAX: usize = 1024;

    /// Checks `text` against the rules of a reason.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty, over 1024 bytes, or holds a
    /// control character other than `\n`.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::Reason, text, Self::MAX, |c| {
            c == '\n' || !c.is_control()
        })?;
        Ok(Self(text.to_owned()))
    }

    /// The reason as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The kind name of an entry that this version of the code does not know.
///
/// 1 to 255 bytes. Its meaning is not checked: the domain cannot know which
/// names are known, so `UnknownKind::new("added")` succeeds, and not making
/// one for a name that is known is the duty of whoever decodes stored items.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnknownKind(String);

impl UnknownKind {
    const MAX: usize = 255;

    /// Checks `text` against the rules of a kind name.
    ///
    /// # Errors
    ///
    /// [`ValueError`] when the text is empty or over 255 bytes.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        check_text(ValueName::UnknownKind, text, Self::MAX, |_| true)?;
        Ok(Self(text.to_owned()))
    }

    /// The name as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repeat(c: char, n: usize) -> String {
        std::iter::repeat_n(c, n).collect()
    }

    fn empty(what: ValueName) -> ValueError {
        ValueError::Empty { what }
    }

    fn too_long(what: ValueName, max: usize, found: usize) -> ValueError {
        ValueError::TooLong { what, max, found }
    }

    #[test]
    fn actor_rules() {
        assert_eq!(Actor::new(""), Err(empty(ValueName::Actor)));
        assert_eq!(
            Actor::new(&repeat('a', 65)),
            Err(too_long(ValueName::Actor, 64, 65))
        );
        assert_eq!(
            Actor::new("a b"),
            Err(ValueError::Forbidden {
                what: ValueName::Actor,
                at: 1
            })
        );
        assert!(matches!(
            Actor::new("a/b"),
            Err(ValueError::Forbidden { at: 1, .. })
        ));
        assert!(Actor::new(&repeat('a', 64)).is_ok());
        assert_eq!(Actor::new("A.b_c-1").expect("valid").as_str(), "A.b_c-1");
    }

    #[test]
    fn uri_refusals() {
        let uri = ValueName::Uri;
        for malformed in [
            "no-colon", "urn:", "1a:x", ":x", "a_b:x", "a:%zz", "a:%4", "a:x%",
        ] {
            assert!(
                matches!(Uri::new(malformed), Err(ValueError::Malformed { what, .. }) if what == uri),
                "{malformed}"
            );
        }
        for forbidden in ["a:é", "a:b c", "a:\"x\"", "a:<x>", "a:\u{7f}"] {
            assert!(
                matches!(Uri::new(forbidden), Err(ValueError::Forbidden { what, .. }) if what == uri),
                "{forbidden}"
            );
        }
        let at_limit = format!("a:{}", repeat('x', 2046));
        assert_eq!(at_limit.len(), 2048);
        assert!(Uri::new(&at_limit).is_ok());
        let over = format!("a:{}", repeat('x', 2047));
        assert_eq!(Uri::new(&over), Err(too_long(uri, 2048, 2049)));
        assert_eq!(Uri::new(""), Err(empty(ValueName::Uri)));
    }

    #[test]
    fn uri_is_kept_as_given() {
        for text in [
            "HTTP://Example.org/%7Euser",
            "urn:x",
            "doc:sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(Uri::new(text).expect("valid").as_str(), text);
        }
        assert_ne!(
            Uri::new("http://h/%7Ea").expect("valid"),
            Uri::new("http://h/~a").expect("valid")
        );
    }

    #[test]
    fn fetched_url_accepts_and_keeps_the_text() {
        for text in [
            "http://example.org",
            "HTTPS://Example.org/a?b#c",
            "http://user@host:8080/",
            "http://a@b@host/",
            "http://[::1]/",
            "http://[::1]x/",
        ] {
            assert_eq!(FetchedUrl::new(text).expect("valid").as_str(), text);
        }
    }

    #[test]
    fn fetched_url_refusals() {
        for text in [
            "http:foo",
            "https://",
            "https:///path",
            "http://:80/",
            "http://user@/",
            "http://[]/",
            "http://[::1/",
            "http://[",
            "urn:x",
            "ftp://h/",
        ] {
            assert!(
                matches!(
                    FetchedUrl::new(text),
                    Err(ValueError::Malformed {
                        what: ValueName::FetchedUrl,
                        ..
                    })
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn fetched_url_names_which_rule_failed() {
        assert!(matches!(
            FetchedUrl::new("http://exa mple.org"),
            Err(ValueError::Forbidden {
                what: ValueName::Uri,
                ..
            })
        ));
        assert!(matches!(
            FetchedUrl::new("no-colon"),
            Err(ValueError::Malformed {
                what: ValueName::Uri,
                ..
            })
        ));
        assert!(matches!(
            FetchedUrl::new("http://"),
            Err(ValueError::Malformed {
                what: ValueName::FetchedUrl,
                ..
            })
        ));
    }

    #[test]
    fn media_type_rules() {
        let m = MediaType::new("Text/Plain").expect("valid");
        assert_eq!(m.as_str(), "text/plain");
        assert_eq!(m, MediaType::new("text/PLAIN").expect("valid"));
        for malformed in ["text", "text/", "/plain", "a/b/c"] {
            assert!(
                matches!(
                    MediaType::new(malformed),
                    Err(ValueError::Malformed {
                        what: ValueName::MediaType,
                        ..
                    })
                ),
                "{malformed}"
            );
        }
        assert_eq!(
            MediaType::new("text/plain;charset=utf-8"),
            Err(ValueError::Forbidden {
                what: ValueName::MediaType,
                at: 10
            })
        );
        assert!(matches!(
            MediaType::new("text/plain; q=1"),
            Err(ValueError::Forbidden { at: 10, .. })
        ));
        assert!(matches!(
            MediaType::new("text/pl@in"),
            Err(ValueError::Forbidden { at: 7, .. })
        ));
        assert!(matches!(
            MediaType::new("text"),
            Err(ValueError::Malformed { .. })
        ));
        let over = format!("a/{}", repeat('b', 126));
        assert_eq!(over.len(), 128);
        assert_eq!(
            MediaType::new(&over),
            Err(too_long(ValueName::MediaType, 127, 128))
        );
        let at_limit = format!("a/{}", repeat('b', 125));
        assert_eq!(at_limit.len(), 127);
        assert!(MediaType::new(&at_limit).is_ok());
        assert_eq!(MediaType::new(""), Err(empty(ValueName::MediaType)));
        assert!(MediaType::new("application/vnd.api+json").is_ok());
    }

    #[test]
    fn file_name_rules() {
        assert_eq!(FileName::new(""), Err(empty(ValueName::FileName)));
        for forbidden in ["a/b", "a\\b", "a\0b", "a\nb", "a\tb", "a\u{7f}b"] {
            assert!(
                matches!(
                    FileName::new(forbidden),
                    Err(ValueError::Forbidden { at: 1, .. })
                ),
                "{forbidden:?}"
            );
        }
        assert_eq!(
            FileName::new(&repeat('a', 256)),
            Err(too_long(ValueName::FileName, 255, 256))
        );
        assert!(FileName::new(&repeat('a', 255)).is_ok());
        assert_eq!(
            FileName::new("report v2.txt").expect("valid").as_str(),
            "report v2.txt"
        );
    }

    #[test]
    fn byte_size_and_timestamp_wrap_their_numbers() {
        assert_eq!(ByteSize::new(u64::MAX).get(), u64::MAX);
        assert_eq!(Timestamp::from_unix_millis(-5).unix_millis(), -5);
        assert!(Timestamp::from_unix_millis(1) < Timestamp::from_unix_millis(2));
    }

    #[test]
    fn tool_rules_name_the_part_that_failed() {
        let ok = repeat('a', 128);
        let over = repeat('a', 129);
        assert!(Tool::new(&ok, &ok).is_ok());
        let tool = Tool::new("extract", "1.0").expect("valid");
        assert_eq!((tool.name(), tool.version()), ("extract", "1.0"));
        assert_eq!(Tool::new("", "1"), Err(empty(ValueName::ToolName)));
        assert_eq!(Tool::new("t", ""), Err(empty(ValueName::ToolVersion)));
        assert!(matches!(
            Tool::new("a\u{1}", "1"),
            Err(ValueError::Forbidden {
                what: ValueName::ToolName,
                at: 1
            })
        ));
        assert!(matches!(
            Tool::new("t", "1\n"),
            Err(ValueError::Forbidden {
                what: ValueName::ToolVersion,
                at: 1
            })
        ));
        assert_eq!(
            Tool::new(&over, "1"),
            Err(too_long(ValueName::ToolName, 128, 129))
        );
        assert_eq!(
            Tool::new("t", &over),
            Err(too_long(ValueName::ToolVersion, 128, 129))
        );
    }

    #[test]
    fn tool_checks_the_name_before_the_version() {
        assert_eq!(Tool::new("", ""), Err(empty(ValueName::ToolName)));
    }

    #[test]
    fn reason_rules() {
        assert_eq!(Reason::new(""), Err(empty(ValueName::Reason)));
        for forbidden in ["a\rb", "a\tb", "a\0b"] {
            assert!(
                matches!(
                    Reason::new(forbidden),
                    Err(ValueError::Forbidden { at: 1, .. })
                ),
                "{forbidden:?}"
            );
        }
        assert_eq!(
            Reason::new(&repeat('a', 1025)),
            Err(too_long(ValueName::Reason, 1024, 1025))
        );
        assert!(Reason::new(&repeat('a', 1024)).is_ok());
        assert_eq!(Reason::new("a\nb").expect("valid").as_str(), "a\nb");
    }

    #[test]
    fn unknown_kind_rules() {
        assert_eq!(UnknownKind::new(""), Err(empty(ValueName::UnknownKind)));
        assert_eq!(
            UnknownKind::new(&repeat('a', 256)),
            Err(too_long(ValueName::UnknownKind, 255, 256))
        );
        assert!(UnknownKind::new(&repeat('a', 255)).is_ok());
        // The meaning is not checked: a name the code knows is accepted.
        assert_eq!(UnknownKind::new("added").expect("valid").as_str(), "added");
    }

    #[test]
    fn the_first_failing_rule_is_the_error() {
        // Empty comes before everything.
        assert_eq!(Actor::new(""), Err(empty(ValueName::Actor)));
        // Too long and holding a forbidden character: the length is reported.
        let long_and_forbidden = format!("{} ", repeat('a', 64));
        assert_eq!(
            Actor::new(&long_and_forbidden),
            Err(too_long(ValueName::Actor, 64, 65))
        );
        // A forbidden character and a malformed shape: the character is reported.
        assert!(matches!(
            Uri::new("1a: x"),
            Err(ValueError::Forbidden {
                what: ValueName::Uri,
                at: 3
            })
        ));
        // Malformed alone is reported as malformed.
        assert!(matches!(
            Uri::new("1a:x"),
            Err(ValueError::Malformed { .. })
        ));
    }
}
