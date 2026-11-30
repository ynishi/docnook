//! How a document is named: its id and the reference that points at it.

use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

use super::error::IdError;

const ID_PREFIX: &str = "sha256:";
const REF_PREFIX: &str = "doc:sha256:";
const DIGEST_HEX_LEN: usize = 64;

/// The identity of a document: the SHA-256 digest of its bytes.
///
/// The text form is `sha256:` followed by 64 lowercase hex digits, and nothing
/// else parses: one spelling per document means two texts are the same
/// document exactly when they are the same string. Parsing is the only way
/// text becomes an id. The hash of bytes is computed by [`DocumentId::digest`]
/// and nowhere else; the other ways to make an id ([`DocumentId::from_bytes`]
/// and `FromStr`) compute none.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentId([u8; 32]);

impl DocumentId {
    /// The id of `bytes`: the SHA-256 digest of them.
    ///
    /// This is the one place that says which document some bytes are. It
    /// takes the bytes as a value and returns a value, so it stays pure; a
    /// caller that must not block while hashing a large body runs it where
    /// blocking is allowed.
    #[must_use]
    pub fn digest(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// Wraps a digest that was computed elsewhere. It checks nothing and
    /// computes nothing.
    #[must_use]
    pub fn from_bytes(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// The digest bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for DocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(ID_PREFIX)?;
        write_hex(&self.0, f)
    }
}

impl FromStr for DocumentId {
    type Err = IdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse(text, ID_PREFIX)
    }
}

/// How anything outside names a document: `doc:sha256:` followed by 64
/// lowercase hex digits.
///
/// A reference and an id are different forms on purpose. An id is what the
/// store keys on; a reference is what a note or a person writes, and its
/// scheme says what it points at. Text in one form is refused as the other.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentRef(DocumentId);

impl DocumentRef {
    /// A reference to `id`. Every id is a valid reference, so nothing is
    /// checked.
    #[must_use]
    pub fn new(id: DocumentId) -> Self {
        Self(id)
    }

    /// The document the reference points at.
    #[must_use]
    pub fn id(&self) -> &DocumentId {
        &self.0
    }
}

impl fmt::Display for DocumentRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REF_PREFIX)?;
        write_hex(&self.0.0, f)
    }
}

impl FromStr for DocumentRef {
    type Err = IdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse(text, REF_PREFIX).map(Self)
    }
}

fn write_hex(digest: &[u8; 32], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    digest.iter().try_for_each(|b| write!(f, "{b:02x}"))
}

/// The value of a digit that has already been checked to be `0-9a-f`.
fn nibble(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit.wrapping_sub(b'0'),
        _ => digit.wrapping_sub(b'a').wrapping_add(10),
    }
}

/// Prefix, then length, then digits: the first rule that fails is the error.
fn parse(text: &str, prefix: &'static str) -> Result<DocumentId, IdError> {
    let rest = text
        .strip_prefix(prefix)
        .ok_or(IdError::MissingPrefix { expected: prefix })?;
    if rest.len() != DIGEST_HEX_LEN {
        return Err(IdError::WrongLength { found: rest.len() });
    }
    if let Some(i) = rest
        .bytes()
        .position(|b| !matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(IdError::NotLowerHex {
            at: prefix.len() + i,
        });
    }
    let mut digest = [0u8; 32];
    for (slot, pair) in digest.iter_mut().zip(rest.as_bytes().chunks_exact(2)) {
        if let [hi, lo] = pair {
            *slot = (nibble(*hi) << 4) | nibble(*lo);
        }
    }
    Ok(DocumentId(digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn id_text(hex: &str) -> String {
        format!("sha256:{hex}")
    }

    fn ref_text(hex: &str) -> String {
        format!("doc:sha256:{hex}")
    }

    #[test]
    fn the_digest_of_known_bytes_is_their_sha256() {
        assert_eq!(
            DocumentId::digest(b"").to_string(),
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            DocumentId::digest(b"abc").to_string(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_reference_made_from_an_id_parses_back() {
        let id: DocumentId = id_text(HEX).parse().expect("valid id");
        let reference = DocumentRef::new(id.clone());
        assert_eq!(reference.id(), &id);
        assert_eq!(reference.to_string(), ref_text(HEX));
        let parsed: DocumentRef = reference.to_string().parse().expect("valid reference");
        assert_eq!(parsed, reference);
    }

    #[test]
    fn id_round_trips() {
        let id: DocumentId = id_text(HEX).parse().expect("valid id");
        assert_eq!(id.to_string(), id_text(HEX));
        assert_eq!(id.as_bytes()[0], 0x01);
        assert_eq!(id.as_bytes()[31], 0xef);
        assert_eq!(DocumentId::from_bytes(*id.as_bytes()), id);
    }

    #[test]
    fn reference_round_trips() {
        let r: DocumentRef = ref_text(HEX).parse().expect("valid reference");
        assert_eq!(r.to_string(), ref_text(HEX));
        assert_eq!(r.id().to_string(), id_text(HEX));
    }

    #[test]
    fn uppercase_is_refused() {
        let upper = HEX.to_uppercase();
        assert!(matches!(
            id_text(&upper).parse::<DocumentId>(),
            Err(IdError::NotLowerHex { at: 17 })
        ));
        assert!(matches!(
            ref_text(&upper).parse::<DocumentRef>(),
            Err(IdError::NotLowerHex { at: 21 })
        ));
    }

    #[test]
    fn wrong_digit_counts_are_refused() {
        let short = &HEX[..63];
        let long = format!("{HEX}0");
        assert_eq!(
            id_text(short).parse::<DocumentId>(),
            Err(IdError::WrongLength { found: 63 })
        );
        assert_eq!(
            id_text(&long).parse::<DocumentId>(),
            Err(IdError::WrongLength { found: 65 })
        );
        assert_eq!(
            ref_text(short).parse::<DocumentRef>(),
            Err(IdError::WrongLength { found: 63 })
        );
        assert_eq!(
            ref_text(&long).parse::<DocumentRef>(),
            Err(IdError::WrongLength { found: 65 })
        );
    }

    #[test]
    fn other_algorithms_and_prefixes_are_refused() {
        for text in [
            format!("sha512:{HEX}"),
            format!("sha-256:{HEX}"),
            HEX.to_string(),
            String::new(),
            format!("SHA256:{HEX}"),
        ] {
            assert_eq!(
                text.parse::<DocumentId>(),
                Err(IdError::MissingPrefix {
                    expected: "sha256:"
                }),
                "{text}"
            );
        }
        assert_eq!(
            format!("doc:sha512:{HEX}").parse::<DocumentRef>(),
            Err(IdError::MissingPrefix {
                expected: "doc:sha256:"
            })
        );
    }

    #[test]
    fn id_and_reference_forms_are_not_interchangeable() {
        assert_eq!(
            id_text(HEX).parse::<DocumentRef>(),
            Err(IdError::MissingPrefix {
                expected: "doc:sha256:"
            })
        );
        assert_eq!(
            ref_text(HEX).parse::<DocumentId>(),
            Err(IdError::MissingPrefix {
                expected: "sha256:"
            })
        );
    }

    #[test]
    fn not_lower_hex_reports_the_position_in_the_whole_text() {
        let mut hex = HEX.to_string();
        hex.replace_range(10..11, "g");
        assert_eq!(
            id_text(&hex).parse::<DocumentId>(),
            Err(IdError::NotLowerHex { at: 7 + 10 })
        );
        assert_eq!(
            ref_text(&hex).parse::<DocumentRef>(),
            Err(IdError::NotLowerHex { at: 11 + 10 })
        );
    }

    #[test]
    fn length_is_checked_before_digits() {
        let two_faults = format!("sha256:{}", HEX[..63].to_uppercase());
        assert_eq!(
            two_faults.parse::<DocumentId>(),
            Err(IdError::WrongLength { found: 63 })
        );
    }

    #[test]
    fn non_ascii_in_the_digest_part_is_not_lower_hex() {
        // 63 ASCII bytes plus one two-byte character is 65 bytes: a length error.
        let long = format!("sha256:{}é", &HEX[..63]);
        assert_eq!(
            long.parse::<DocumentId>(),
            Err(IdError::WrongLength { found: 65 })
        );
        // 62 ASCII bytes plus one two-byte character is 64 bytes: a digit error.
        let exact = format!("sha256:{}é", &HEX[..62]);
        assert_eq!(
            exact.parse::<DocumentId>(),
            Err(IdError::NotLowerHex { at: 7 + 62 })
        );
    }
}
