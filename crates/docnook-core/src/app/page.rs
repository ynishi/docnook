//! The values of [`Library::summaries`](super::Library::summaries): where a page
//! starts, how many documents it holds, and what it returned.

use thiserror::Error;

use crate::domain::{DocumentId, Record};

/// Where a page of [`Library::summaries`](super::Library::summaries) starts.
///
/// The documents are in the order of their ids, so a page is read from the start
/// or from after an id, and an offset is never used: a document added or removed
/// between two pages moves no other document into or out of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// From the first document.
    First,
    /// From the first document whose id is greater than this one. The id itself
    /// is not in the page, and it need not be the id of a document the location
    /// lists.
    After(DocumentId),
}

/// What follows a page of [`Library::summaries`](super::Library::summaries).
///
/// The caller does not work out from the number of records whether there is
/// more: this says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// The page holds the last document of the listing it was cut from.
    End,
    /// There are documents after this id. Start the next page `After` it.
    After(DocumentId),
}

/// The number of documents of one page: at least 1 and at most [`PageSize::MAX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageSize(u32);

/// A number that is not a [`PageSize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PageSizeError {
    /// The number is 0 or more than [`PageSize::MAX`].
    #[error("a page holds from 1 to {max} documents, not {given}", max = PageSize::MAX.get())]
    OutOfRange {
        /// The number that was given.
        given: u32,
    },
}

impl PageSize {
    /// The most documents one page holds.
    pub const MAX: Self = Self(200);

    /// The number of documents of a page when the caller does not say.
    pub const DEFAULT: Self = Self(100);

    /// A page size, when `count` is from 1 to [`PageSize::MAX`].
    ///
    /// It is a `const fn`, so that a front end can make its own default as a
    /// constant: a number out of range then does not compile.
    ///
    /// # Errors
    ///
    /// [`PageSizeError::OutOfRange`] when `count` is 0 or more than
    /// [`PageSize::MAX`].
    pub const fn new(count: u32) -> Result<Self, PageSizeError> {
        if count == 0 || count > Self::MAX.0 {
            Err(PageSizeError::OutOfRange { given: count })
        } else {
            Ok(Self(count))
        }
    }

    /// The number of documents.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// One page of [`Library::summaries`](super::Library::summaries): the records of
/// up to a page's number of documents in the order of their ids, and what comes
/// next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    records: Vec<Record>,
    next: Next,
}

impl Page {
    pub(super) fn new(records: Vec<Record>, next: Next) -> Self {
        Self { records, next }
    }

    /// The records, in the order of the ids of their documents.
    #[must_use]
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// Whether there is more, and where it starts.
    #[must_use]
    pub fn next(&self) -> &Next {
        &self.next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_size_is_from_one_to_the_most() {
        assert_eq!(
            PageSize::new(0),
            Err(PageSizeError::OutOfRange { given: 0 })
        );
        assert_eq!(PageSize::new(1).map(PageSize::get), Ok(1));
        assert_eq!(PageSize::new(200), Ok(PageSize::MAX));
        assert_eq!(
            PageSize::new(201),
            Err(PageSizeError::OutOfRange { given: 201 })
        );
        assert_eq!(PageSize::DEFAULT.get(), 100);
        assert_eq!(PageSize::MAX.get(), 200);
    }
}
