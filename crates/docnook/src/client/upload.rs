//! What an add sends: [`Upload`], the bytes with the id they hash to and what is said of
//! them. The bytes are read once, and the id and the request are made from that one reading.

use std::io;
use std::path::{Path, PathBuf};

use docnook_core::domain::{DocumentId, FileName, MediaType, Origin, ValueError};
use thiserror::Error;

/// What is said of the bytes of an add, apart from the bytes.
///
/// A field that is not given has a default that depends on where the bytes came from, and the
/// defaults are [`Upload`]'s to give: nothing is guessed from the content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    /// The media type; when it is not given, `application/octet-stream` for a file and
    /// `text/plain` for text.
    pub media_type: Option<MediaType>,
    /// The file name the bytes had; when it is not given, the last element of the path of a
    /// file, and none for text.
    pub file_name: Option<FileName>,
    /// Where the document came from.
    pub origin: Origin,
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            media_type: None,
            file_name: None,
            origin: Origin::ByHand,
        }
    }
}

/// Why an upload could not be made.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum UploadError {
    /// The file cannot be read.
    #[error("the file `{}` cannot be read", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// The last element of the path is not a file name the record takes, and none was given.
    #[error("the file name taken from the path is not valid; give one")]
    FileName(#[source] ValueError),
    /// The last element of the path is not text (UTF-8), and no file name was given.
    #[error("the file name taken from the path is not text; give one")]
    FileNameNotText,
    /// The hashing did not finish.
    #[error("the bytes could not be hashed")]
    Hash(#[source] io::Error),
    /// The default media type is not accepted as a media type. It is a fixed text that is, so
    /// this is a fault in the library, which the error says rather than hides.
    #[error("the default media type is not a media type")]
    DefaultMediaType(#[source] ValueError),
}

/// The bytes of an add, the id they hash to, and what is said of them. Only the ways below
/// make one, and each makes the id from the bytes it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub(crate) id: DocumentId,
    pub(crate) bytes: Vec<u8>,
    pub(crate) media_type: MediaType,
    pub(crate) file_name: Option<FileName>,
    pub(crate) origin: Origin,
}

impl Upload {
    /// The upload of a file: its bytes are read in whole, with the media type
    /// `application/octet-stream` and the file name the last element of the path unless
    /// `meta` says otherwise.
    ///
    /// # Errors
    ///
    /// [`UploadError`].
    pub async fn from_path(path: &Path, meta: Meta) -> Result<Self, UploadError> {
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|source| UploadError::Read {
                path: path.to_path_buf(),
                source,
            })?;
        // A name that is not text is not dropped in silence: the record would not have the
        // name the path says it has.
        let name = match path.file_name() {
            Some(name) => match name.to_str() {
                Some(text) => Some(text),
                None if meta.file_name.is_none() => return Err(UploadError::FileNameNotText),
                None => None,
            },
            None => None,
        };
        Self::from_file(name, bytes, meta).await
    }

    /// The upload of the bytes of a file that were read elsewhere, which had `name`: the
    /// defaults are those of [`Upload::from_path`].
    ///
    /// # Errors
    ///
    /// [`UploadError::FileName`] when the name is not one the record takes and `meta` gives
    /// none; [`UploadError::Hash`].
    pub async fn from_file(
        name: Option<&str>,
        bytes: Vec<u8>,
        meta: Meta,
    ) -> Result<Self, UploadError> {
        let file_name = match (meta.file_name, name) {
            (Some(given), _) => Some(given),
            (None, Some(name)) => Some(FileName::new(name).map_err(UploadError::FileName)?),
            (None, None) => None,
        };
        let media_type = match meta.media_type {
            Some(given) => given,
            None => octet_stream()?,
        };
        Self::made(bytes, media_type, file_name, meta.origin).await
    }

    /// The upload of text, or of bytes that are not from a file, with the media type
    /// `text/plain` unless `meta` says otherwise, and no file name unless `meta` gives one.
    ///
    /// # Errors
    ///
    /// [`UploadError::Hash`].
    pub async fn from_bytes(bytes: Vec<u8>, meta: Meta) -> Result<Self, UploadError> {
        let media_type = match meta.media_type {
            Some(given) => given,
            None => plain_text()?,
        };
        Self::made(bytes, media_type, meta.file_name, meta.origin).await
    }

    /// The id the bytes hash to.
    #[must_use]
    pub fn id(&self) -> &DocumentId {
        &self.id
    }

    /// The bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The media type that will be stated.
    #[must_use]
    pub fn media_type(&self) -> &MediaType {
        &self.media_type
    }

    /// The file name that will be stated.
    #[must_use]
    pub fn file_name(&self) -> Option<&FileName> {
        self.file_name.as_ref()
    }

    /// Hashes the bytes where blocking is allowed, and keeps both.
    async fn made(
        bytes: Vec<u8>,
        media_type: MediaType,
        file_name: Option<FileName>,
        origin: Origin,
    ) -> Result<Self, UploadError> {
        let (id, bytes) = tokio::task::spawn_blocking(move || (DocumentId::digest(&bytes), bytes))
            .await
            .map_err(|source| UploadError::Hash(io::Error::other(source)))?;
        Ok(Self {
            id,
            bytes,
            media_type,
            file_name,
            origin,
        })
    }
}

/// The media type of a file that does not say.
fn octet_stream() -> Result<MediaType, UploadError> {
    MediaType::new("application/octet-stream").map_err(UploadError::DefaultMediaType)
}

/// The media type of text that does not say. It has no parameter: a media type here has none.
fn plain_text() -> Result<MediaType, UploadError> {
    MediaType::new("text/plain").map_err(UploadError::DefaultMediaType)
}
