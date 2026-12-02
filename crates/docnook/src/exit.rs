//! What a command's end is: [`Outcome`] says how a command ended, and [`Exit`] is the exit
//! code it has, in one mapping, [`Exit::from`]. The variants of [`Exit`] and their docs are
//! the table of exit codes that `docnook --help` and the "Command line" section of the
//! crate doc point at; the table is not written anywhere else.
//!
//! Nothing outside this module names `std::process::ExitCode`, and nothing here prints.
//!
//! ```text
//!   a command ──> Outcome { Done | Verdict(Verdict) | Failed(CommandError) }
//!                    │
//!                    └── Exit::from(&Outcome) ──> Exit ──> the process's exit code
//! ```

use std::io;
use std::path::PathBuf;
use std::process::{ExitCode, Termination};

use docnook::app::Verdict;
use docnook::client::{ConflictKind, Failure, TokenError, UrlError};
use thiserror::Error;

/// The exit code of a command, and what it says about how the command ended.
///
/// A script can tell by the code whether to try again (`TryLater`), to fix its own call
/// (`Usage`), to look at the documents (`NeedsAttention`, `Damaged`), or to give up
/// (`Failure`). The code of each kind of [`Failure`] is decided by [`Exit::from`] and by
/// nothing else; this is what it decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// The command did what it was asked, and a verify found nothing that needs attention.
    Ok = 0,
    /// The command failed in a way that asking again does not change, and that is none of the
    /// others: the server failed (`internal`, `store_denied`), the address is not the
    /// server's (no route, a redirect, no connection, an answer that cannot be read), the
    /// document is larger than the server takes, a file on this machine cannot be read or
    /// written, or the server answered with a status and a code this version does not know
    /// (except 503, which is `TryLater`).
    Failure = 1,
    /// The call is wrong and nothing was sent, or the server said a value is wrong: an
    /// argument the parser refuses, a value that does not meet the rules of its type (a media
    /// type, an id, a link), a missing or wrong token or address, a token file others can read,
    /// an output file that already exists, or a binary document that would be written to a
    /// terminal. Fix the call.
    Usage = 2,
    /// The document is not stored, or was removed, or a link was asked on a document that is
    /// not stored.
    NotFound = 3,
    /// The server does not accept the token, or the token may not delete.
    Auth = 4,
    /// The bytes are not as they should be: the stored bytes are missing or corrupt, the
    /// bytes received do not hash to the id asked for, or the server received other bytes than
    /// were sent. Run a verify; one that sets aside moves corrupt bytes out of the way.
    Damaged = 5,
    /// The same call may succeed later: the server or its storage is busy or unavailable, the
    /// server did not answer in time, or a write was not read back intact (add again).
    TryLater = 6,
    /// A verify ran, and some document needs attention (see `Report::verdict` in
    /// `docnook::app`, which says which). The command itself worked.
    NeedsAttention = 7,
}

impl Exit {
    /// Every code, in the order of their numbers.
    pub const ALL: [Self; 8] = [
        Self::Ok,
        Self::Failure,
        Self::Usage,
        Self::NotFound,
        Self::Auth,
        Self::Damaged,
        Self::TryLater,
        Self::NeedsAttention,
    ];

    /// The number the process exits with.
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// A few words for the code, for the table in `--help`: the docs of each variant say the
    /// rest.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "done",
            Self::Failure => "failed",
            Self::Usage => "the call is wrong",
            Self::NotFound => "the document is not stored or was removed",
            Self::Auth => "the token is not accepted or may not do this",
            Self::Damaged => "the bytes are not as they should be",
            Self::TryLater => "try again later",
            Self::NeedsAttention => "a verify found something that needs attention",
        }
    }

    /// The table of codes for `--help`.
    #[must_use]
    pub fn table() -> String {
        let mut text = String::from("Exit codes:\n");
        for code in Self::ALL {
            text.push_str(&format!("  {}  {}\n", code.code(), code.label()));
        }
        text
    }
}

/// What `main` returns: the process ends with the code of the variant.
impl Termination for Exit {
    fn report(self) -> ExitCode {
        ExitCode::from(self.code())
    }
}

/// How a command ended.
#[derive(Debug)]
pub enum Outcome {
    /// It did what it was asked.
    Done,
    /// A verify ran: it is [`Verdict::Clean`] or not.
    Verdict(Verdict),
    /// It could not do it.
    Failed(CommandError),
}

/// Why a command could not do what it was asked.
#[derive(Debug, Error)]
pub enum CommandError {
    /// The arguments are wrong: the parser refused them, or a value does not meet the rules
    /// of its type.
    #[error(transparent)]
    Usage(#[from] UsageError),
    /// The server's answer or the exchange failed.
    #[error(transparent)]
    Server(#[from] Failure),
    /// The address or the token is missing or wrong.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// A file on this machine cannot be read or written.
    #[error("{0}")]
    Local(#[from] io::Error),
    /// The command would do something it does not do.
    #[error(transparent)]
    Refused(#[from] LocalRefusal),
}

/// A call that is wrong, in a sentence. It does not repeat the value that was wrong when the
/// value may be a secret.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct UsageError(pub String);

/// What is wrong with the address or the token. None of these says the token.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// No address was given: use `--server` or `DOCNOOK_URL`.
    #[error("no server address: give `--server <url>` or set DOCNOOK_URL")]
    NoServer,
    /// No token was given: use `--token-file`, `DOCNOOK_TOKEN_FILE` or `DOCNOOK_TOKEN`.
    #[error("no token: give `--token-file <path>`, or set DOCNOOK_TOKEN_FILE or DOCNOOK_TOKEN")]
    NoToken,
    /// The address is not one a token may be sent to.
    #[error(transparent)]
    Url(#[from] UrlError),
    /// The token or its file is not usable.
    #[error(transparent)]
    Token(#[from] TokenError),
}

/// What this command will not do on this machine.
#[derive(Debug, Error)]
pub enum LocalRefusal {
    /// A file asked for with `-o` is already there. A document is not written over it.
    #[error("`{}` already exists; it is not overwritten", .0.display())]
    OutputExists(PathBuf),
    /// The bytes are not text, or are text with a control character other than a tab or a
    /// line break, and standard output is a terminal. Use `-o <file>`, or send the output
    /// somewhere that is not a terminal.
    #[error(
        "the document is not text, or has control characters, and standard output is a terminal; use `-o <file>`"
    )]
    BinaryToTerminal,
}

impl From<&Outcome> for Exit {
    /// The one mapping from how a command ended to its exit code.
    fn from(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Done => Self::Ok,
            Outcome::Verdict(verdict) => match verdict {
                Verdict::Clean => Self::Ok,
                Verdict::NeedsAttention => Self::NeedsAttention,
            },
            Outcome::Failed(error) => match error {
                CommandError::Usage(_) | CommandError::Config(_) | CommandError::Refused(_) => {
                    Self::Usage
                }
                CommandError::Local(_) => Self::Failure,
                CommandError::Server(failure) => Self::from(failure),
            },
        }
    }
}

impl From<&Failure> for Exit {
    /// The code of a failure of the exchange or of the server's answer.
    fn from(failure: &Failure) -> Self {
        match failure {
            Failure::Unauthorized | Failure::Forbidden => Self::Auth,
            Failure::Rejected { .. } => Self::Usage,
            Failure::Mismatch { .. } | Failure::Damaged(_) | Failure::Integrity { .. } => {
                Self::Damaged
            }
            Failure::NotStored(_) | Failure::Removed(_) => Self::NotFound,
            Failure::Conflict { kind, .. } => match kind {
                ConflictKind::Corrupt => Self::Damaged,
                ConflictKind::NotStored => Self::NotFound,
            },
            Failure::Unavailable { .. } | Failure::TimedOut(_) | Failure::ReadBack => {
                Self::TryLater
            }
            Failure::Unknown { status: 503, .. } => Self::TryLater,
            Failure::TooLarge
            | Failure::NoRoute { .. }
            | Failure::StoreDenied
            | Failure::Internal
            | Failure::Unknown { .. }
            | Failure::Redirected
            | Failure::Connect(_)
            | Failure::Decode(_) => Self::Failure,
            // `Failure` is `#[non_exhaustive]`, so a version of the library that has more
            // kinds of failure than this one lists is still a failure here; the table in
            // the tests lists every kind this version has.
            _ => Self::Failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use docnook::api::{AdditionDto, ContentDto, ErrorCodeDto, ErrorDto, FetchedDto, RecordedDto};
    use docnook::domain::DocumentId;

    use super::*;

    fn stated() -> RecordedDto<AdditionDto> {
        RecordedDto {
            at: 1,
            actor: "someone".to_owned(),
            value: AdditionDto {
                size: 1,
                media_type: "text/plain".to_owned(),
                file_name: None,
            },
        }
    }

    fn unknown(status: u16) -> Failure {
        Failure::Unknown {
            status,
            error: ErrorDto {
                code: "later".to_owned(),
                message: "a later version".to_owned(),
            },
        }
    }

    fn server(failure: Failure) -> Outcome {
        Outcome::Failed(CommandError::Server(failure))
    }

    /// Every outcome a command can end with, and its exit code.
    fn table() -> Vec<(&'static str, Outcome, Exit)> {
        let id = DocumentId::from_bytes([1; 32]);
        vec![
            ("done", Outcome::Done, Exit::Ok),
            ("verify, clean", Outcome::Verdict(Verdict::Clean), Exit::Ok),
            (
                "verify, needs attention",
                Outcome::Verdict(Verdict::NeedsAttention),
                Exit::NeedsAttention,
            ),
            ("unauthorized", server(Failure::Unauthorized), Exit::Auth),
            ("forbidden", server(Failure::Forbidden), Exit::Auth),
            (
                "rejected",
                server(Failure::Rejected {
                    code: ErrorCodeDto::Invalid,
                    message: "m".to_owned(),
                }),
                Exit::Usage,
            ),
            (
                "mismatch",
                server(Failure::Mismatch {
                    code: ErrorCodeDto::DigestMismatch,
                    message: "m".to_owned(),
                }),
                Exit::Damaged,
            ),
            ("too large", server(Failure::TooLarge), Exit::Failure),
            (
                "no route",
                server(Failure::NoRoute {
                    code: ErrorCodeDto::NotFound,
                }),
                Exit::Failure,
            ),
            (
                "not stored",
                server(Failure::NotStored(Box::new(FetchedDto::NotStored {
                    content: ContentDto::Absent,
                }))),
                Exit::NotFound,
            ),
            (
                "removed",
                server(Failure::Removed(Box::new(FetchedDto::NotStored {
                    content: ContentDto::Absent,
                }))),
                Exit::NotFound,
            ),
            (
                "damaged",
                server(Failure::Damaged(Box::new(FetchedDto::Missing {
                    added: stated(),
                }))),
                Exit::Damaged,
            ),
            (
                "conflict, corrupt",
                server(Failure::Conflict {
                    kind: ConflictKind::Corrupt,
                    message: "m".to_owned(),
                }),
                Exit::Damaged,
            ),
            (
                "conflict, not stored",
                server(Failure::Conflict {
                    kind: ConflictKind::NotStored,
                    message: "m".to_owned(),
                }),
                Exit::NotFound,
            ),
            ("store denied", server(Failure::StoreDenied), Exit::Failure),
            ("read back", server(Failure::ReadBack), Exit::TryLater),
            ("internal", server(Failure::Internal), Exit::Failure),
            ("unknown 400", server(unknown(400)), Exit::Failure),
            ("unknown 500", server(unknown(500)), Exit::Failure),
            ("unknown 503", server(unknown(503)), Exit::TryLater),
            (
                "unavailable",
                server(Failure::Unavailable {
                    code: ErrorCodeDto::Unavailable,
                    retry_after: Some(Duration::from_secs(5)),
                }),
                Exit::TryLater,
            ),
            (
                "integrity",
                server(Failure::Integrity {
                    expected: id.clone(),
                    actual: DocumentId::from_bytes([2; 32]),
                }),
                Exit::Damaged,
            ),
            ("redirected", server(Failure::Redirected), Exit::Failure),
            (
                "an unusable usage",
                Outcome::Failed(CommandError::Usage(UsageError("bad".to_owned()))),
                Exit::Usage,
            ),
            (
                "no server",
                Outcome::Failed(CommandError::Config(ConfigError::NoServer)),
                Exit::Usage,
            ),
            (
                "no token",
                Outcome::Failed(CommandError::Config(ConfigError::NoToken)),
                Exit::Usage,
            ),
            (
                "a bad address",
                Outcome::Failed(CommandError::Config(ConfigError::Url(UrlError::NotSecure))),
                Exit::Usage,
            ),
            (
                "a bad token",
                Outcome::Failed(CommandError::Config(ConfigError::Token(TokenError::Empty))),
                Exit::Usage,
            ),
            (
                "a file that cannot be read",
                Outcome::Failed(CommandError::Local(io::Error::other("a file"))),
                Exit::Failure,
            ),
            (
                "an output that exists",
                Outcome::Failed(CommandError::Refused(LocalRefusal::OutputExists(
                    PathBuf::from("out"),
                ))),
                Exit::Usage,
            ),
            (
                "a binary to a terminal",
                Outcome::Failed(CommandError::Refused(LocalRefusal::BinaryToTerminal)),
                Exit::Usage,
            ),
        ]
    }

    #[test]
    fn every_outcome_has_its_exit_code() {
        for (name, outcome, expected) in table() {
            assert_eq!(Exit::from(&outcome), expected, "{name}");
        }
    }

    /// `Exit::ALL` is a list, written by hand, because a list of the variants of an enum
    /// cannot be derived without a library for it. It is guarded here instead: the match
    /// lists every variant (a variant that is added stops this from compiling), and each
    /// number from 0 to the last is the code of exactly one variant, which `ALL` has once.
    #[test]
    fn all_lists_every_exit_once() {
        fn number(exit: Exit) -> u8 {
            match exit {
                Exit::Ok => 0,
                Exit::Failure => 1,
                Exit::Usage => 2,
                Exit::NotFound => 3,
                Exit::Auth => 4,
                Exit::Damaged => 5,
                Exit::TryLater => 6,
                Exit::NeedsAttention => 7,
            }
        }
        let last = number(Exit::NeedsAttention);
        for n in 0..=last {
            let having: Vec<Exit> = Exit::ALL
                .into_iter()
                .filter(|exit| number(*exit) == n)
                .collect();
            assert_eq!(having.len(), 1, "{n} is the code of {having:?}");
            assert_eq!(having[0].code(), n);
        }
        assert_eq!(Exit::ALL.len(), usize::from(last) + 1);
    }

    #[test]
    fn every_exit_code_is_used_and_numbered_as_its_place() {
        let used: Vec<Exit> = table()
            .iter()
            .map(|(_, outcome, _)| Exit::from(outcome))
            .collect();
        for (place, exit) in Exit::ALL.iter().enumerate() {
            assert_eq!(usize::from(exit.code()), place);
            assert!(
                used.contains(exit),
                "{exit:?} is the code of no outcome in the table"
            );
            assert!(!exit.label().is_empty());
        }
        assert!(Exit::table().contains("7  a verify found something"));
    }
}
