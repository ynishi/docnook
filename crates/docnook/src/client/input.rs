//! What a front end gives the client as text, made into the values the client takes: the one
//! place that says how the media type, the file name, the origin and the level of a call are
//! read, so that the command and the MCP server, which both start from the raw arguments of a
//! call, do not each read them their own way.
//!
//! The origin and the level are given as the shapes of `docnook_core::api` (`OriginDto`,
//! `LevelDto`): they are the sums the surface has, in text and numbers, and the constructor
//! of each value in the domain decides whether they are valid.

use docnook_core::api::{LevelDto, OriginDto, ParseError, parse};
use docnook_core::domain::{FileName, Level, MediaType, ValueError};
use thiserror::Error;

use super::upload::Meta;

/// Which argument of a call is not valid, and the rule it breaks. The sentence does not repeat
/// the value.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum InputError {
    /// The media type.
    #[error("the media type is not valid: {0}")]
    MediaType(#[source] ValueError),
    /// The file name.
    #[error("the file name is not valid: {0}")]
    FileName(#[source] ValueError),
    /// The origin: its url, its id, its tool.
    #[error("the origin is not valid: {0}")]
    Origin(#[source] ParseError),
    /// The level.
    #[error("the level is not valid: {0}")]
    Level(#[source] ParseError),
}

impl Meta {
    /// What is said of the bytes of an add, from the text of a call: each value through the
    /// constructor of its type, so that what comes out meets its rules.
    ///
    /// The media type and the file name are as they are given, and a [`Meta`] that has none
    /// leaves them to [`Upload`](super::Upload), which has the defaults.
    ///
    /// # Errors
    ///
    /// [`InputError`] for the first argument that breaks its rule.
    pub fn from_parts(
        media_type: Option<&str>,
        file_name: Option<&str>,
        origin: &OriginDto,
    ) -> Result<Self, InputError> {
        let media_type = media_type
            .map(MediaType::new)
            .transpose()
            .map_err(InputError::MediaType)?;
        let file_name = file_name
            .map(FileName::new)
            .transpose()
            .map_err(InputError::FileName)?;
        let origin = parse::origin(origin).map_err(InputError::Origin)?;
        Ok(Self {
            media_type,
            file_name,
            origin,
        })
    }
}

/// The level a call names.
///
/// # Errors
///
/// [`InputError::Level`] when it is a sample that is not one part of one or more.
pub fn level(shape: &LevelDto) -> Result<Level, InputError> {
    parse::level(shape).map_err(InputError::Level)
}

#[cfg(test)]
mod tests {
    use docnook_core::domain::Origin;

    use super::*;

    #[test]
    fn what_a_call_says_of_a_document() {
        let meta =
            Meta::from_parts(Some("Text/Plain"), Some("a.txt"), &OriginDto::ByHand).expect("valid");
        assert_eq!(meta.media_type.expect("a type").as_str(), "text/plain");
        assert_eq!(meta.file_name.expect("a name").as_str(), "a.txt");
        assert_eq!(meta.origin, Origin::ByHand);
        let bare = Meta::from_parts(None, None, &OriginDto::ByHand).expect("valid");
        assert_eq!(bare, Meta::default());

        let fetched = OriginDto::Fetched {
            url: "https://example.org/a".to_owned(),
            retrieved_at: 7,
        };
        assert!(matches!(
            Meta::from_parts(None, None, &fetched)
                .expect("valid")
                .origin,
            Origin::Fetched { .. }
        ));
        assert!(matches!(
            Meta::from_parts(Some("text/plain; q=1"), None, &OriginDto::ByHand),
            Err(InputError::MediaType(_))
        ));
        assert!(matches!(
            Meta::from_parts(None, Some("a/b"), &OriginDto::ByHand),
            Err(InputError::FileName(_))
        ));
        let derived = |from: &str, tool: &str| OriginDto::Derived {
            from: from.to_owned(),
            tool: tool.to_owned(),
            version: "1".to_owned(),
        };
        let id = format!("sha256:{}", "0".repeat(64));
        assert!(Meta::from_parts(None, None, &derived(&id, "extract")).is_ok());
        assert!(matches!(
            Meta::from_parts(None, None, &derived("not an id", "extract")),
            Err(InputError::Origin(ParseError::Id(_)))
        ));
        assert!(matches!(
            Meta::from_parts(None, None, &derived(&id, "")),
            Err(InputError::Origin(ParseError::Value(_)))
        ));
        assert!(matches!(
            Meta::from_parts(
                None,
                None,
                &OriginDto::Fetched {
                    url: String::new(),
                    retrieved_at: 0
                }
            ),
            Err(InputError::Origin(ParseError::Value(_)))
        ));
    }

    #[test]
    fn the_levels_a_call_may_name() {
        assert_eq!(level(&LevelDto::Exists).expect("valid"), Level::Exists);
        assert_eq!(level(&LevelDto::Content).expect("valid"), Level::Content);
        assert!(matches!(
            level(&LevelDto::Sample { part: 1, of: 4 }),
            Ok(Level::Sample(_))
        ));
        assert!(matches!(
            level(&LevelDto::Sample { part: 4, of: 4 }),
            Err(InputError::Level(_))
        ));
        assert!(matches!(
            level(&LevelDto::Sample { part: 0, of: 0 }),
            Err(InputError::Level(_))
        ));
    }
}
