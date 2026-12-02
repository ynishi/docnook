//! The token a client sends: [`Token`], which never shows its text, and the one place
//! a token is read from a file.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// A bearer token. The text is held and sent and is never shown: `Debug` and `Display`
/// both write `<redacted>`, so a token that finds its way into a log line, an error or a
/// `{:?}` of something that holds it is not leaked.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Why a token could not be made. None of these says the token.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TokenError {
    /// The text is empty, or only blanks. Give the token itself.
    #[error("the token is empty")]
    Empty,
    /// The text has a character that cannot be sent in a header: a token is visible
    /// ASCII with no blank inside it. A newline inside the text is the usual cause; only
    /// the blanks around the token are dropped.
    #[error("the token has a character that cannot be sent in a header")]
    NotHeaderText,
    /// The file cannot be read. Check that the path is the token's file.
    #[error("the token file `{}` cannot be read", path.display())]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The file can be read by its group or by others (on a system that has such
    /// permissions). A token that others can read is not a secret; make the file readable
    /// by its owner only, or say that this is meant.
    #[error("the token file `{}` can be read by others; make it readable by its owner only", path.display())]
    ReadableByOthers {
        /// The file.
        path: PathBuf,
    },
}

impl Token {
    /// The token the text is, without the blanks around it.
    ///
    /// # Errors
    ///
    /// [`TokenError::Empty`] or [`TokenError::NotHeaderText`].
    pub fn new(text: &str) -> Result<Self, TokenError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(TokenError::Empty);
        }
        if !text.chars().all(|c| c.is_ascii_graphic()) {
            return Err(TokenError::NotHeaderText);
        }
        Ok(Self(text.to_owned()))
    }

    /// The token a file holds, without the blanks around it.
    ///
    /// On a system with permission bits, a file that its group or others can read is
    /// refused unless `allow_readable_by_others` says that is meant. The check is of the
    /// file as it stands when it is asked, and is advice to the person who keeps the
    /// token: it does not stand between the file and a process that can read it.
    ///
    /// # Errors
    ///
    /// [`TokenError`] for a file that cannot be read, that others can read, or whose text
    /// is not a token.
    pub async fn read(path: &Path, allow_readable_by_others: bool) -> Result<Self, TokenError> {
        let unreadable = |source| TokenError::Unreadable {
            path: path.to_path_buf(),
            source,
        };
        if !allow_readable_by_others && readable_by_others(path).await.map_err(unreadable)? {
            return Err(TokenError::ReadableByOthers {
                path: path.to_path_buf(),
            });
        }
        let text = tokio::fs::read_to_string(path).await.map_err(unreadable)?;
        Self::new(&text)
    }

    /// The text, for the one header that carries it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

/// Whether the group or others can read the file.
#[cfg(unix)]
async fn readable_by_others(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let found = tokio::fs::metadata(path).await?;
    Ok(found.permissions().mode() & 0o044 != 0)
}

/// A system without permission bits has nothing to ask.
#[cfg(not(unix))]
async fn readable_by_others(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_never_shows_its_text() {
        let token = Token::new("  throwaway-token-0001 \n").expect("a token");
        assert_eq!(format!("{token}"), "<redacted>");
        assert_eq!(format!("{token:?}"), "<redacted>");
        assert_eq!(format!("{:?}", Some(token.clone())), "Some(<redacted>)");
        assert_eq!(token.expose(), "throwaway-token-0001");
    }

    #[test]
    fn a_token_is_visible_ascii_without_blanks_inside() {
        assert!(matches!(Token::new(""), Err(TokenError::Empty)));
        assert!(matches!(Token::new(" \n\t"), Err(TokenError::Empty)));
        assert!(matches!(
            Token::new("two words"),
            Err(TokenError::NotHeaderText)
        ));
        assert!(matches!(
            Token::new("one\ntwo"),
            Err(TokenError::NotHeaderText)
        ));
        assert!(matches!(
            Token::new("tokén"),
            Err(TokenError::NotHeaderText)
        ));
    }

    #[test]
    fn no_error_says_the_token() {
        let secret = "throwaway-secret-0002 and more";
        let error = Token::new(secret).expect_err("not a token");
        assert!(!error.to_string().contains("throwaway-secret"));
        assert!(!format!("{error:?}").contains("throwaway-secret"));
    }
}
