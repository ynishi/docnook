//! What a tool says when it did not do what it was asked: [`ToolError`] gathers every way a
//! tool can fail, and [`failure`] is the one place that makes the result with `isError: true`.
//!
//! No other file of this module makes an error result. A tool returns `Result<_, ToolError>`
//! and collects its failures with `?`; rmcp turns an `Err` into the result [`failure`] made.
//!
//! What the text says is chosen so that it can be read by a model that is not trusted with
//! more than it needs: it names no token, no address of the server, no place of the storage
//! and no path on this machine. The sentences of the server are those it wrote for a client
//! (`names no place and no credential`), and a failure of the file system is told by its kind.
//!
//! A verify that finds something is not a failure of the tool: it ran, and its result says
//! what it found, with the verdict.

use std::io;

use docnook::client::Failure;
use rmcp::ErrorData;
use rmcp::handler::server::tool::IntoCallToolResult;
use rmcp::model::{CallToolResponse, CallToolResult, ContentBlock};
use schemars::JsonSchema;
use serde::Serialize;
use thiserror::Error;

use super::params::InputError;
use super::root::{Refused, RootError};

/// Why a tool did not do what it was asked.
#[derive(Debug, Error)]
pub enum ToolError {
    /// The server did not do it, or could not be asked.
    #[error(transparent)]
    Server(#[from] Failure),
    /// The path or the file is not one the file tools take.
    #[error(transparent)]
    Refused(#[from] Refused),
    /// The file system failed.
    #[error("the file system failed: {0}")]
    Local(#[from] io::Error),
    /// An argument is not valid.
    #[error(transparent)]
    Input(#[from] InputError),
}

impl From<RootError> for ToolError {
    fn from(error: RootError) -> Self {
        match error {
            RootError::Refused(refused) => Self::Refused(refused),
            RootError::Io(source) => Self::Local(source),
        }
    }
}

/// The result of a tool that failed: `isError: true`, with what failed and why, as the
/// structured content and as the text that is the same.
///
/// Every variant is listed, so a way to fail that is added stops this from compiling until
/// it is told here.
#[must_use]
pub fn failure(error: &ToolError) -> CallToolResult {
    let (kind, message) = match error {
        ToolError::Server(failure) => (FailureKind::Server, failure.to_string()),
        ToolError::Refused(refused) => (FailureKind::Refused, refused.to_string()),
        // What the system said carries a path or a name; its kind is enough to act on.
        ToolError::Local(source) => (
            FailureKind::Local,
            format!("the file system failed: {}", source.kind()),
        ),
        ToolError::Input(input) => (FailureKind::Input, input.to_string()),
    };
    let output = FailureOutput {
        error: FailureBody {
            kind,
            message: message.clone(),
        },
    };
    match serde_json::to_value(&output) {
        Ok(shape) => CallToolResult::structured_error(shape),
        // The shape holds a name and a sentence and cannot fail to be written; if it did, the
        // sentence still reaches the model.
        Err(_) => CallToolResult::error(vec![ContentBlock::text(message)]),
    }
}

/// What a failed tool returns: one object, which says what kind of failure it was and why.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FailureOutput {
    /// The failure.
    error: FailureBody,
}

/// What failed, and the sentence for it.
#[derive(Debug, Serialize, JsonSchema)]
struct FailureBody {
    /// Which of the ways to fail it was.
    kind: FailureKind,
    /// A sentence that names no token, no address and no path on this machine.
    message: String,
}

/// The ways a tool fails, by whose failure it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum FailureKind {
    /// The server did not do it, or could not be asked.
    Server,
    /// The path or the file is not one the file tools take.
    Refused,
    /// The file system failed.
    Local,
    /// An argument is not valid.
    Input,
}

impl IntoCallToolResult for ToolError {
    fn into_call_tool_result(self) -> Result<CallToolResponse, ErrorData> {
        Ok(failure(&self).into())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use docnook::api::{ErrorCodeDto, ErrorDto};
    use docnook::client::{ConflictKind, Failure};
    use docnook::domain::{MediaType, ValueError};

    use super::*;

    fn kind_and_message(result: &CallToolResult) -> (String, String) {
        assert_eq!(result.is_error, Some(true));
        let structured = result.structured_content.as_ref().expect("structured");
        // The text block says the same as the structured content.
        let text = result
            .content
            .iter()
            .filter_map(|block| block.as_text().map(|text| text.text.clone()))
            .collect::<String>();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).expect("json"),
            *structured
        );
        (
            structured["error"]["kind"]
                .as_str()
                .expect("kind")
                .to_owned(),
            structured["error"]["message"]
                .as_str()
                .expect("message")
                .to_owned(),
        )
    }

    /// Every way a tool can fail, and what it says.
    #[test]
    fn every_failure_is_an_error_result() {
        let media = MediaType::new("a b").expect_err("not a media type");
        let table: Vec<(&str, ToolError, &str, &str)> = vec![
            (
                "unauthorized",
                Failure::Unauthorized.into(),
                "server",
                "does not accept the token",
            ),
            (
                "unavailable",
                Failure::Unavailable {
                    code: ErrorCodeDto::Busy,
                    retry_after: Some(Duration::from_secs(5)),
                }
                .into(),
                "server",
                "try again",
            ),
            (
                "conflict",
                Failure::Conflict {
                    kind: ConflictKind::NotStored,
                    message: "the document is not stored; add its bytes first".to_owned(),
                }
                .into(),
                "server",
                "not stored",
            ),
            (
                "unknown",
                Failure::Unknown {
                    status: 502,
                    error: ErrorDto {
                        code: String::new(),
                        message: "not an error".to_owned(),
                    },
                }
                .into(),
                "server",
                "502",
            ),
            ("exists", Refused::Exists.into(), "refused", "already"),
            ("symlink", Refused::Link.into(), "refused", "symbolic link"),
            (
                "the file system",
                io::Error::from(io::ErrorKind::PermissionDenied).into(),
                "local",
                "permission denied",
            ),
            (
                "a root error that is a refusal",
                RootError::Refused(Refused::ParentDir).into(),
                "refused",
                "..",
            ),
            (
                "a root error that is the file system's",
                RootError::Io(io::Error::from(io::ErrorKind::NotFound)).into(),
                "local",
                "not found",
            ),
            (
                "an argument",
                InputError::Call(docnook::client::InputError::MediaType(media)).into(),
                "input",
                "media type",
            ),
        ];
        for (name, error, kind, contains) in table {
            let result = failure(&error);
            let (found_kind, message) = kind_and_message(&result);
            assert_eq!(found_kind, kind, "{name}");
            assert!(
                message.to_lowercase().contains(contains),
                "{name}: {message}"
            );
        }
    }

    #[test]
    fn what_the_file_system_said_is_not_repeated() {
        let error = io::Error::other("failed at /srv/private-area/secret/path");
        let (_, message) = kind_and_message(&failure(&ToolError::Local(error)));
        assert!(!message.contains("/srv/private-area"), "{message}");
    }

    #[test]
    fn a_tool_error_becomes_an_error_result_for_the_protocol() {
        let response = ToolError::Refused(Refused::Exists)
            .into_call_tool_result()
            .expect("a result, not a protocol error");
        let CallToolResponse::Complete(result) = response else {
            panic!("not a complete result");
        };
        assert_eq!(result.is_error, Some(true));
        // And through the `Result` of a handler, which sets the flag as well.
        let handled: Result<CallToolResult, ToolError> = Err(InputError::Uri(ValueError::Empty {
            what: docnook::domain::ValueName::Uri,
        })
        .into());
        let CallToolResponse::Complete(result) = handled
            .into_call_tool_result()
            .expect("a result, not a protocol error")
        else {
            panic!("not a complete result");
        };
        assert_eq!(result.is_error, Some(true));
    }
}
