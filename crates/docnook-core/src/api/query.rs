//! The query strings of the HTTP surface as shapes: the names of the parameters of an add, an
//! unlink, a remove and a list of summaries, written once, for the client that makes the query and the server that
//! reads it.
//!
//! | path | parameters |
//! |---|---|
//! | `POST /v1/documents/{id}` | `size` (required, whole bytes), `media_type`, `file_name`, `origin` |
//! | `DELETE /v1/documents/{id}` | `reason` (required) |
//! | `DELETE /v1/documents/{id}/links` | `uri` (required) |
//! | `GET /v1/summaries` | `after` (an id), `limit` (whole number of documents) |
//!
//! `origin` is the name of a kind of origin ([`OriginKindDto`]; `by_hand` when it is not given):
//! `fetched` takes `url` and `retrieved_at`, in milliseconds since the Unix epoch, and
//! `derived` takes `from`, `tool` and `version`. A parameter that the path, or the chosen
//! origin, does not take is a [`QueryFault::NotTaken`], and so is one that is given twice a
//! [`QueryFault::Repeated`]: the request says what it means, or it is not read.
//!
//! These shapes hold text and numbers and no rule of the domain: what a media type or a link may
//! be is decided by the constructor of the value, by whoever reads the shape (the server does,
//! in `docnook-server`'s `http::query`). The names are here; the text of a value is not
//! percent-encoded or decoded here, which is the business of whoever has the URL.

use std::collections::BTreeMap;
use std::str::FromStr;

use thiserror::Error;

use super::dto::{OriginDto, OriginKindDto};

// The names of the parameters. They are public so that whoever reads a value of a parameter
// and says which one was wrong (the server, which gives each value to the constructor of its
// type) says it by the name written here, and spells none of them again.

/// `size` of an add.
pub const SIZE: &str = "size";
/// `media_type` of an add.
pub const MEDIA_TYPE: &str = "media_type";
/// `file_name` of an add.
pub const FILE_NAME: &str = "file_name";
/// `origin` of an add: the name of a kind of origin.
pub const ORIGIN: &str = "origin";
/// `url` of an add whose origin is `fetched`.
pub const URL: &str = "url";
/// `retrieved_at` of an add whose origin is `fetched`.
pub const RETRIEVED_AT: &str = "retrieved_at";
/// `from` of an add whose origin is `derived`.
pub const FROM: &str = "from";
/// `tool` of an add whose origin is `derived`.
pub const TOOL: &str = "tool";
/// `version` of an add whose origin is `derived`.
pub const VERSION: &str = "version";
/// `reason` of a remove.
pub const REASON: &str = "reason";
/// `uri` of an unlink.
pub const URI: &str = "uri";

/// `after` of a list of summaries: the id to start after.
pub const AFTER: &str = "after";
/// `limit` of a list of summaries: the most documents of the page.
pub const LIMIT: &str = "limit";

/// A query string that does not say what a path takes. The sentence names the parameter and
/// the rule, and never repeats the value.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum QueryFault {
    /// A parameter that this path does not take (or, for an origin, that the chosen origin
    /// does not take).
    #[error("the query has a parameter that this request does not take")]
    NotTaken,
    /// A parameter that is given more than once.
    #[error("the parameter `{name}` is given more than once")]
    Repeated {
        /// The parameter.
        name: &'static str,
    },
    /// A parameter that is needed and not given.
    #[error("the parameter `{name}` is needed")]
    Missing {
        /// The parameter.
        name: &'static str,
    },
    /// A value that is not what its parameter is.
    #[error("the parameter `{name}` is not valid: {why}")]
    Bad {
        /// The parameter.
        name: &'static str,
        /// The rule.
        why: String,
    },
}

/// The parameters of a query that a path takes, decoded, each name at most once.
struct Params {
    values: BTreeMap<&'static str, String>,
}

impl Params {
    /// Takes the pairs, which may be only the names in `allowed`.
    fn read<K: AsRef<str>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
        allowed: &[&'static str],
    ) -> Result<Self, QueryFault> {
        let mut values = BTreeMap::new();
        for (name, value) in pairs {
            let Some(&name) = allowed.iter().find(|&&known| known == name.as_ref()) else {
                return Err(QueryFault::NotTaken);
            };
            if values.insert(name, value.into()).is_some() {
                return Err(QueryFault::Repeated { name });
            }
        }
        Ok(Self { values })
    }

    fn take(&mut self, name: &'static str) -> Option<String> {
        self.values.remove(name)
    }

    fn need(&mut self, name: &'static str) -> Result<String, QueryFault> {
        self.take(name).ok_or(QueryFault::Missing { name })
    }

    /// Every parameter has been taken.
    fn done(self) -> Result<(), QueryFault> {
        if self.values.is_empty() {
            Ok(())
        } else {
            Err(QueryFault::NotTaken)
        }
    }
}

/// What the query of an add says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddQueryDto {
    /// The size the client says the bytes are.
    pub size: u64,
    /// The media type; when it is not given, the one of the `Content-Type` of the request.
    pub media_type: Option<String>,
    /// The file name the bytes had.
    pub file_name: Option<String>,
    /// Where the document came from.
    pub origin: OriginDto,
}

impl AddQueryDto {
    /// The parameters of the query, in the order they are written.
    #[must_use]
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = vec![(SIZE, self.size.to_string())];
        if let Some(media_type) = &self.media_type {
            pairs.push((MEDIA_TYPE, media_type.clone()));
        }
        if let Some(file_name) = &self.file_name {
            pairs.push((FILE_NAME, file_name.clone()));
        }
        pairs.push((ORIGIN, self.origin.kind().as_str().to_owned()));
        match &self.origin {
            OriginDto::ByHand => {}
            OriginDto::Fetched { url, retrieved_at } => {
                pairs.push((URL, url.clone()));
                pairs.push((RETRIEVED_AT, retrieved_at.to_string()));
            }
            OriginDto::Derived {
                from,
                tool,
                version,
            } => {
                pairs.push((FROM, from.clone()));
                pairs.push((TOOL, tool.clone()));
                pairs.push((VERSION, version.clone()));
            }
        }
        pairs
    }

    /// Reads the query of an add from its decoded pairs.
    ///
    /// # Errors
    ///
    /// [`QueryFault`] for a parameter that is not taken, given twice, missing or not a
    /// number or a name of a kind where it should be.
    pub fn from_pairs<K: AsRef<str>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self, QueryFault> {
        let mut params = Params::read(
            pairs,
            &[
                SIZE,
                MEDIA_TYPE,
                FILE_NAME,
                ORIGIN,
                URL,
                RETRIEVED_AT,
                FROM,
                TOOL,
                VERSION,
            ],
        )?;
        let size = params.need(SIZE)?;
        let size = size.parse::<u64>().map_err(|_| QueryFault::Bad {
            name: SIZE,
            why: "not a whole number of bytes".to_owned(),
        })?;
        let media_type = params.take(MEDIA_TYPE);
        let file_name = params.take(FILE_NAME);
        let kind = match params.take(ORIGIN) {
            None => OriginKindDto::ByHand,
            Some(name) => OriginKindDto::from_str(&name).map_err(|_| QueryFault::Bad {
                name: ORIGIN,
                why: format!("not one of {}", OriginKindDto::choices()),
            })?,
        };
        let origin = match kind {
            OriginKindDto::ByHand => OriginDto::ByHand,
            OriginKindDto::Fetched => {
                let url = params.need(URL)?;
                let at = params.need(RETRIEVED_AT)?;
                OriginDto::Fetched {
                    url,
                    retrieved_at: at.parse::<i64>().map_err(|_| QueryFault::Bad {
                        name: RETRIEVED_AT,
                        why: "not a whole number of milliseconds".to_owned(),
                    })?,
                }
            }
            OriginKindDto::Derived => OriginDto::Derived {
                from: params.need(FROM)?,
                tool: params.need(TOOL)?,
                version: params.need(VERSION)?,
            },
        };
        params.done()?;
        Ok(Self {
            size,
            media_type,
            file_name,
            origin,
        })
    }
}

/// What the query of a remove says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveQueryDto {
    /// Why the document is removed.
    pub reason: String,
}

impl RemoveQueryDto {
    /// The parameters of the query.
    #[must_use]
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![(REASON, self.reason.clone())]
    }

    /// Reads the query of a remove from its decoded pairs.
    ///
    /// # Errors
    ///
    /// [`QueryFault`] for a parameter that is not taken, given twice or missing.
    pub fn from_pairs<K: AsRef<str>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self, QueryFault> {
        let mut params = Params::read(pairs, &[REASON])?;
        let reason = params.need(REASON)?;
        params.done()?;
        Ok(Self { reason })
    }
}

/// What the query of an unlink says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlinkQueryDto {
    /// The link to take off.
    pub uri: String,
}

impl UnlinkQueryDto {
    /// The parameters of the query.
    #[must_use]
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![(URI, self.uri.clone())]
    }

    /// Reads the query of an unlink from its decoded pairs.
    ///
    /// # Errors
    ///
    /// [`QueryFault`] for a parameter that is not taken, given twice or missing.
    pub fn from_pairs<K: AsRef<str>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self, QueryFault> {
        let mut params = Params::read(pairs, &[URI])?;
        let uri = params.need(URI)?;
        params.done()?;
        Ok(Self { uri })
    }
}

/// What the query of a list of summaries says.
///
/// `after` stays text: whether it is an id is decided where the value is made (the
/// server's `http::query`). `limit` is a number here, and whether it is a size a page
/// can have is decided there too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummariesQueryDto {
    /// The id to start after; the first page when it is not given.
    pub after: Option<String>,
    /// The most documents of the page; the server's default when it is not given.
    pub limit: Option<u32>,
}

impl SummariesQueryDto {
    /// The parameters of the query, in the order they are written.
    #[must_use]
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if let Some(after) = &self.after {
            pairs.push((AFTER, after.clone()));
        }
        if let Some(limit) = self.limit {
            pairs.push((LIMIT, limit.to_string()));
        }
        pairs
    }

    /// Reads the query of a list of summaries from its decoded pairs.
    ///
    /// # Errors
    ///
    /// [`QueryFault`] for a parameter that is not taken, given twice or, for `limit`, not
    /// a whole number.
    pub fn from_pairs<K: AsRef<str>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Self, QueryFault> {
        let mut params = Params::read(pairs, &[AFTER, LIMIT])?;
        let after = params.take(AFTER);
        let limit = params
            .take(LIMIT)
            .map(|text| {
                text.parse::<u32>().map_err(|_| QueryFault::Bad {
                    name: LIMIT,
                    why: "not a whole number of documents".to_owned(),
                })
            })
            .transpose()?;
        params.done()?;
        Ok(Self { after, limit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn origins() -> Vec<OriginDto> {
        vec![
            OriginDto::ByHand,
            OriginDto::Fetched {
                url: "https://example.org/a?b=c d".to_owned(),
                retrieved_at: -5,
            },
            OriginDto::Derived {
                from: "sha256:00".to_owned(),
                tool: "extract".to_owned(),
                version: "1.2".to_owned(),
            },
        ]
    }

    #[test]
    fn what_is_written_is_read_back_for_every_origin() {
        for origin in origins() {
            let written = AddQueryDto {
                size: 12,
                media_type: Some("text/plain".to_owned()),
                file_name: Some("a b.txt".to_owned()),
                origin,
            };
            let back = AddQueryDto::from_pairs(written.pairs()).expect("read");
            assert_eq!(back, written);
            let bare = AddQueryDto {
                media_type: None,
                file_name: None,
                ..written
            };
            assert_eq!(AddQueryDto::from_pairs(bare.pairs()).expect("read"), bare);
        }
        let removing = RemoveQueryDto {
            reason: "not needed\nat all".to_owned(),
        };
        assert_eq!(
            RemoveQueryDto::from_pairs(removing.pairs()).expect("read"),
            removing
        );
        let unlinking = UnlinkQueryDto {
            uri: "https://example.org/x".to_owned(),
        };
        assert_eq!(
            UnlinkQueryDto::from_pairs(unlinking.pairs()).expect("read"),
            unlinking
        );
    }

    #[test]
    fn the_names_are_the_ones_of_the_table() {
        let by_hand = AddQueryDto {
            size: 1,
            media_type: Some("a/b".to_owned()),
            file_name: Some("f".to_owned()),
            origin: OriginDto::ByHand,
        };
        let names: Vec<&str> = by_hand.pairs().iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["size", "media_type", "file_name", "origin"]);
        let all: Vec<Vec<&str>> = origins()
            .into_iter()
            .map(|origin| {
                AddQueryDto {
                    size: 1,
                    media_type: None,
                    file_name: None,
                    origin,
                }
                .pairs()
                .iter()
                .map(|(name, _)| *name)
                .collect()
            })
            .collect();
        assert_eq!(all[1], ["size", "origin", "url", "retrieved_at"]);
        assert_eq!(all[2], ["size", "origin", "from", "tool", "version"]);
        assert_eq!(
            RemoveQueryDto::from_pairs([("reason", "r")])
                .expect("read")
                .reason,
            "r"
        );
        assert_eq!(
            UnlinkQueryDto::from_pairs([("uri", "u")])
                .expect("read")
                .uri,
            "u"
        );
    }

    #[test]
    fn a_query_that_does_not_say_what_the_path_takes_is_a_fault() {
        let add = |list: &[(&str, &str)]| AddQueryDto::from_pairs(pairs(list));
        assert_eq!(
            add(&[("size", "1")]).expect("read").origin,
            OriginDto::ByHand
        );
        assert_eq!(add(&[]), Err(QueryFault::Missing { name: "size" }));
        assert_eq!(
            add(&[("size", "1"), ("size", "2")]),
            Err(QueryFault::Repeated { name: "size" })
        );
        assert_eq!(
            add(&[("size", "1"), ("sise", "2")]),
            Err(QueryFault::NotTaken)
        );
        // A parameter of another origin is not taken.
        assert_eq!(
            add(&[("size", "1"), ("from", "x")]),
            Err(QueryFault::NotTaken)
        );
        assert_eq!(
            add(&[("size", "1"), ("origin", "fetched"), ("url", "u")]),
            Err(QueryFault::Missing {
                name: "retrieved_at"
            })
        );
        assert!(matches!(
            add(&[("size", "-1")]),
            Err(QueryFault::Bad { name: "size", .. })
        ));
        assert!(matches!(
            add(&[("size", "1"), ("origin", "guessed")]),
            Err(QueryFault::Bad { name: "origin", .. })
        ));
        assert!(matches!(
            add(&[
                ("size", "1"),
                ("origin", "fetched"),
                ("url", "u"),
                ("retrieved_at", "yesterday")
            ]),
            Err(QueryFault::Bad {
                name: "retrieved_at",
                ..
            })
        ));
        assert_eq!(
            RemoveQueryDto::from_pairs(pairs(&[])),
            Err(QueryFault::Missing { name: "reason" })
        );
        assert_eq!(
            UnlinkQueryDto::from_pairs(pairs(&[("uri", "a"), ("reason", "b")])),
            Err(QueryFault::NotTaken)
        );
    }

    #[test]
    fn the_query_of_summaries_is_read_back_as_it_was_written() {
        for written in [
            SummariesQueryDto::default(),
            SummariesQueryDto {
                after: Some("sha256:00".to_owned()),
                limit: None,
            },
            SummariesQueryDto {
                after: None,
                limit: Some(7),
            },
            SummariesQueryDto {
                after: Some("not an id, which is the server's to say".to_owned()),
                limit: Some(0),
            },
        ] {
            assert_eq!(
                SummariesQueryDto::from_pairs(written.pairs()).expect("read"),
                written
            );
        }
        let both = SummariesQueryDto {
            after: Some("a".to_owned()),
            limit: Some(3),
        };
        let names: Vec<&str> = both.pairs().iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["after", "limit"]);
    }

    #[test]
    fn a_query_of_summaries_that_says_something_else_is_a_fault() {
        let read = |list: &[(&str, &str)]| SummariesQueryDto::from_pairs(pairs(list));
        assert_eq!(read(&[]), Ok(SummariesQueryDto::default()));
        assert_eq!(
            read(&[("limit", "1"), ("limit", "2")]),
            Err(QueryFault::Repeated { name: "limit" })
        );
        assert_eq!(read(&[("size", "1")]), Err(QueryFault::NotTaken));
        for text in ["many", "-1", "1.5", "4294967296", ""] {
            assert!(
                matches!(
                    read(&[("limit", text)]),
                    Err(QueryFault::Bad { name: "limit", .. })
                ),
                "{text:?}"
            );
        }
    }
}
