//! The command's arguments and what each command does: the definition of the parser here is
//! the only description of the commands (`docnook --help`), and each command is one function
//! that calls the client of `docnook::client` and tells what it found.
//!
//! ```text
//!   argv ──> Cli (clap) ──> a command ──> Client ──> the server
//!                              │
//!                              └──> Outcome ──> Exit::from ──> the exit code
//! ```
//!
//! What goes to standard output is the result: for `get` the bytes, otherwise a few lines of
//! text or, with `--json`, the shape the server answered with (so a script reads the same
//! fields the HTTP surface has). Errors and everything else go to standard error; with
//! `--json` an error is one JSON object, `{"error": {"exit": N, "message": ".."}}`, and that
//! includes arguments the parser refuses, for which `--json` is found by [`wants_json`] since
//! the parser has not said (`--help` and `--version` stay text). The token is never an
//! argument and never printed.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use clap::error::ErrorKind;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use docnook::api::{
    AddedDto, AttemptDto, BytesWriteDto, ContentDto, FindingDto, ItemErrorDto, LevelDto, LineDto,
    OriginDto, RecordDto, RemovedDto, ReportDto, VerdictDto, WroteDto, parse,
};
use docnook::client::{
    self, Body, Client, Document, Failure, Meta, ServerUrl, Token, TokenError, Upload, UploadError,
    classify,
};
use docnook::domain::{DocumentId, Level, Reason, Uri};
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::exit::{CommandError, ConfigError, Exit, LocalRefusal, Outcome, UsageError};
use crate::mcp;

/// Documents kept as they were, on a server.
#[derive(Debug, Parser)]
#[command(name = "docnook", version, about, long_about = None)]
struct Cli {
    #[command(flatten)]
    connection: Connection,
    /// Write the result as the JSON the server answered with, and errors as JSON on standard error
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

/// Where the server is and how to prove who is asking. The token is never an argument: a
/// secret in an argument is in the process list and in the shell's history. Give it in a
/// file with `--token-file` or `DOCNOOK_TOKEN_FILE` (read first), or in `DOCNOOK_TOKEN`.
#[derive(Debug, Args)]
struct Connection {
    /// The address of the server: `https`, or `http` for this machine
    #[arg(long, global = true, env = "DOCNOOK_URL", value_name = "URL")]
    server: Option<String>,
    /// The file that holds the token (the variable DOCNOOK_TOKEN holds the token itself)
    #[arg(long, global = true, env = "DOCNOOK_TOKEN_FILE", value_name = "PATH")]
    token_file: Option<PathBuf>,
    /// Use a token file that others can read, which is refused otherwise
    #[arg(long, global = true)]
    allow_insecure_token_file: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Add a file: its bytes are kept under the SHA-256 of them
    Add(AddArgs),
    /// Write the bytes of a document to standard output, or to a new file
    Get {
        /// The id of the document, `sha256:` and 64 hex digits
        id: String,
        /// Write to this new file; it is an error if it exists
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Show what is known of a document besides its bytes
    Record {
        /// The id of the document
        id: String,
    },
    /// List the ids of the documents
    List,
    /// Attach a link to a document
    Link {
        /// The id of the document
        id: String,
        /// The link
        uri: String,
    },
    /// Take a link off a document
    Unlink {
        /// The id of the document
        id: String,
        /// The link
        uri: String,
    },
    /// Remove a document (the token must be one that may delete)
    Remove {
        /// The id of the document
        id: String,
        /// Why
        #[arg(long)]
        reason: String,
    },
    /// Check that what the records say is stored is stored and intact
    Verify(LevelArgs),
    /// Verify, and move the bytes that are corrupt out of the name's way (the token must be
    /// one that may delete)
    SetAside(LevelArgs),
    /// Print the id of a file; no server is asked
    Digest {
        /// The file
        file: PathBuf,
    },
    /// Serve MCP over standard input and output, for a coding agent
    Mcp(McpArgs),
}

#[derive(Debug, Args)]
struct AddArgs {
    /// The file to add
    file: PathBuf,
    /// The media type of the bytes, `type/subtype`; `application/octet-stream` when it is not given
    #[arg(long, value_name = "TYPE")]
    media_type: Option<String>,
    /// The file name to record; the last element of the path when it is not given
    #[arg(long, value_name = "NAME")]
    file_name: Option<String>,
    /// Where the document came from; by hand when it is not said
    #[command(subcommand)]
    origin: Option<OriginArgs>,
}

#[derive(Debug, Subcommand)]
enum OriginArgs {
    /// Added by hand, with nothing further to say
    ByHand,
    /// Fetched from a URL
    Fetched {
        /// Where the bytes were fetched from
        #[arg(long)]
        url: String,
        /// When, in milliseconds since the Unix epoch
        #[arg(long, value_name = "MILLISECONDS")]
        retrieved_at: i64,
    },
    /// Made from another document by a tool
    Derived {
        /// The id of the document this was made from
        #[arg(long)]
        from: String,
        /// The name of the tool
        #[arg(long)]
        tool: String,
        /// The version of the tool
        #[arg(long)]
        version: String,
    },
}

#[derive(Debug, Args)]
struct LevelArgs {
    /// How much to look into; `exists` when it is not said
    #[command(subcommand)]
    level: Option<LevelCommand>,
}

/// The levels, as the arguments each takes: `--part` and `--of` are the arguments of `sample`
/// and of nothing else, so the parser cannot be given them with another level, or `sample`
/// without them.
#[derive(Debug, Subcommand)]
enum LevelCommand {
    /// Ask the size of each document
    Exists,
    /// Read and hash each document
    Content,
    /// Read and hash one part of the documents, ask the size of the rest
    Sample {
        /// Which part to read, counting from zero
        #[arg(long)]
        part: u64,
        /// How many parts there are
        #[arg(long)]
        of: u64,
    },
}

#[derive(Debug, Args)]
struct McpArgs {
    /// The directory whose files the tools may read and write; the current directory when it is not given
    #[arg(long, env = "DOCNOOK_MCP_ROOT", value_name = "DIR")]
    root: Option<PathBuf>,
    /// Offer only the tools that do not write anything (the ones that say they are read only)
    #[arg(long)]
    read_only: bool,
}

/// Parses the arguments and runs the command they name. Output is written as it is made; the
/// error of a command is written when it ends, and the outcome is returned.
pub async fn run(args: impl IntoIterator<Item = OsString>) -> Outcome {
    let args: Vec<OsString> = args.into_iter().collect();
    let json_asked = wants_json(&args);
    let cli = match parse_arguments(args) {
        Ok(cli) => cli,
        Err(error) => return refused_by_parser(&error, json_asked),
    };
    let json = cli.json;
    let outcome = match command(cli).await {
        Ok(outcome) => outcome,
        Err(error) => Outcome::Failed(error),
    };
    tell_failure(&outcome, json);
    outcome
}

/// Whether the arguments ask for `--json`, for when the parser has refused them and has not
/// said. This is the one place that decides it from the raw arguments, and it looks at nothing
/// but this: after the program name and before the first `--`, a token that is exactly
/// `--json`. (A value that is `--json` is not told from the flag; that is the price of not
/// guessing more.)
fn wants_json(args: &[OsString]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|argument| argument.as_os_str() != "--")
        .any(|argument| argument.as_os_str() == "--json")
}

fn parse_arguments(args: impl IntoIterator<Item = OsString>) -> Result<Cli, clap::Error> {
    let matches = Cli::command()
        .after_help(Exit::table())
        .try_get_matches_from(args)?;
    Cli::from_arg_matches(&matches)
}

/// What the parser said: help and the version are an answer, in the parser's own text on
/// standard output; anything else is a call that is wrong. A call that is wrong is told in the
/// parser's own text, or, when `json` is asked for ([`wants_json`]), as the one JSON object
/// every other error of a command is.
fn refused_by_parser(error: &clap::Error, json: bool) -> Outcome {
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            // Nothing more can be said when standard output is closed.
            if error.print().is_err() {
                return Outcome::Failed(CommandError::Local(std::io::Error::other(
                    "the help could not be written",
                )));
            }
            Outcome::Done
        }
        _ if json => {
            let message = error.render().to_string();
            let outcome = Outcome::Failed(CommandError::Usage(UsageError(
                message.trim_end().to_owned(),
            )));
            tell_failure(&outcome, true);
            outcome
        }
        _ => {
            let note = match error.print() {
                Ok(()) => "the arguments are wrong",
                Err(_) => "the arguments are wrong, and the message could not be written",
            };
            Outcome::Failed(CommandError::Usage(UsageError(note.to_owned())))
        }
    }
}

/// Writes how a command failed, when it did.
fn tell_failure(outcome: &Outcome, json: bool) {
    if let Outcome::Failed(error) = outcome {
        tell(Exit::from(outcome), error, json);
    }
}

/// Writes the error of a command to standard error: the sentence and what is behind it, as
/// text, or as one JSON object.
fn tell(exit: Exit, error: &CommandError, json: bool) {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    let object = ErrorOutput {
        error: ErrorBody {
            exit: exit.code(),
            message: text.clone(),
        },
    };
    match serde_json::to_string(&object) {
        Ok(line) if json => eprintln!("{line}"),
        Ok(_) | Err(_) => eprintln!("docnook: {text}"),
    }
}

async fn command(cli: Cli) -> Result<Outcome, CommandError> {
    let Cli {
        connection,
        json,
        command,
    } = cli;
    match command {
        Command::Digest { file } => digest(&file, json).await,
        Command::Add(args) => add(&connect(&connection).await?, args, json).await,
        Command::Get { id, output } => {
            get(
                &connect(&connection).await?,
                &document_id(&id)?,
                output,
                json,
            )
            .await
        }
        Command::Record { id } => {
            let record = connect(&connection)
                .await?
                .record(&document_id(&id)?)
                .await?;
            show(json, &record, || describe_record(&record))
        }
        Command::List => {
            let list = connect(&connection).await?.list().await?;
            show(json, &list, || list.documents.join("\n"))
        }
        Command::Link { id, uri } => {
            let record = connect(&connection)
                .await?
                .link(&document_id(&id)?, &link(&uri)?)
                .await?;
            show(json, &record, || describe_record(&record))
        }
        Command::Unlink { id, uri } => {
            let record = connect(&connection)
                .await?
                .unlink(&document_id(&id)?, &link(&uri)?)
                .await?;
            show(json, &record, || describe_record(&record))
        }
        Command::Remove { id, reason } => {
            let reason =
                Reason::new(&reason).map_err(|why| usage(&format!("the reason: {why}")))?;
            let removed = connect(&connection)
                .await?
                .remove(&document_id(&id)?, &reason)
                .await?;
            show(json, &removed, || describe_removed(&removed))
        }
        Command::Verify(args) => {
            let report = connect(&connection).await?.verify(&level(&args)?).await?;
            verdict(json, &report)
        }
        Command::SetAside(args) => {
            let report = connect(&connection)
                .await?
                .set_aside(&level(&args)?)
                .await?;
            verdict(json, &report)
        }
        Command::Mcp(args) => serve(&connection, args).await,
    }
}

/// A wrong call, in a sentence.
fn usage(text: &str) -> CommandError {
    CommandError::Usage(UsageError(text.to_owned()))
}

/// The client the address and the token make.
async fn connect(connection: &Connection) -> Result<Client, CommandError> {
    let Some(server) = &connection.server else {
        return Err(ConfigError::NoServer.into());
    };
    let server = ServerUrl::parse(server).map_err(ConfigError::Url)?;
    let token = match (&connection.token_file, std::env::var("DOCNOOK_TOKEN")) {
        (Some(path), _) => Token::read(path, connection.allow_insecure_token_file)
            .await
            .map_err(ConfigError::Token)?,
        (None, Ok(text)) => Token::new(&text).map_err(ConfigError::Token)?,
        // A token that is set and is not text is a token that cannot be sent, not a missing one.
        (None, Err(std::env::VarError::NotUnicode(_))) => {
            return Err(ConfigError::Token(TokenError::NotHeaderText).into());
        }
        (None, Err(std::env::VarError::NotPresent)) => return Err(ConfigError::NoToken.into()),
    };
    Client::new(server, token).map_err(|source| CommandError::Server(Failure::Connect(source)))
}

fn document_id(text: &str) -> Result<DocumentId, CommandError> {
    parse::document_id(text).map_err(|why| usage(&format!("the id: {why}")))
}

fn link(text: &str) -> Result<Uri, CommandError> {
    Uri::new(text).map_err(|why| usage(&format!("the link: {why}")))
}

/// The level the arguments name: they are made into the shape of the surface, and the one
/// reading of a level, `client::level`, says whether it is valid.
fn level(args: &LevelArgs) -> Result<Level, CommandError> {
    let shape = match &args.level {
        None | Some(LevelCommand::Exists) => LevelDto::Exists,
        Some(LevelCommand::Content) => LevelDto::Content,
        Some(LevelCommand::Sample { part, of }) => LevelDto::Sample {
            part: *part,
            of: *of,
        },
    };
    client::level(&shape).map_err(|why| usage(&why.to_string()))
}

/// What `digest --json` prints.
#[derive(Debug, Serialize)]
struct DigestOutput {
    id: String,
}

/// What `get -o --json` prints.
#[derive(Debug, Serialize)]
struct WroteOutput {
    path: String,
    id: String,
    media_type: String,
    size: usize,
}

/// What an error is with `--json`: one object, on standard error.
#[derive(Debug, Serialize)]
struct ErrorOutput {
    error: ErrorBody,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    exit: u8,
    message: String,
}

/// A line of JSON for a shape that is made here.
fn json_line<T: Serialize>(shape: &T) -> Result<String, CommandError> {
    Ok(serde_json::to_string(shape).map_err(std::io::Error::other)?)
}

async fn digest(file: &Path, json: bool) -> Result<Outcome, CommandError> {
    let bytes = tokio::fs::read(file).await?;
    let id = tokio::task::spawn_blocking(move || DocumentId::digest(&bytes))
        .await
        .map_err(std::io::Error::other)?;
    if json {
        println!("{}", json_line(&DigestOutput { id: id.to_string() })?);
    } else {
        println!("{id}");
    }
    Ok(Outcome::Done)
}

/// Where the document came from, as the arguments say it.
fn origin_shape(origin: Option<OriginArgs>) -> OriginDto {
    match origin {
        None | Some(OriginArgs::ByHand) => OriginDto::ByHand,
        Some(OriginArgs::Fetched { url, retrieved_at }) => OriginDto::Fetched { url, retrieved_at },
        Some(OriginArgs::Derived {
            from,
            tool,
            version,
        }) => OriginDto::Derived {
            from,
            tool,
            version,
        },
    }
}

async fn add(client: &Client, args: AddArgs, json: bool) -> Result<Outcome, CommandError> {
    let meta = Meta::from_parts(
        args.media_type.as_deref(),
        args.file_name.as_deref(),
        &origin_shape(args.origin),
    )
    .map_err(|why| usage(&why.to_string()))?;
    let upload = Upload::from_path(&args.file, meta)
        .await
        .map_err(|error| match error {
            UploadError::Read { path, source } => CommandError::Local(std::io::Error::new(
                source.kind(),
                format!("the file `{}` cannot be read: {source}", path.display()),
            )),
            other => usage(&other.to_string()),
        })?;
    let added = client.add(upload).await?;
    show(json, &added, || describe_added(&added))
}

async fn get(
    client: &Client,
    id: &DocumentId,
    output: Option<PathBuf>,
    json: bool,
) -> Result<Outcome, CommandError> {
    // A file that is there already is said before the document is fetched; `write_new` is
    // what holds, for one that is made meanwhile.
    if let Some(path) = &output
        && tokio::fs::symlink_metadata(path).await.is_ok()
    {
        return Err(LocalRefusal::OutputExists(path.clone()).into());
    }
    let document = client.get(id).await?;
    match output {
        Some(path) => {
            write_new(&path, &document.bytes).await?;
            if json {
                println!(
                    "{}",
                    json_line(&WroteOutput {
                        path: path.display().to_string(),
                        id: id.to_string(),
                        media_type: document.media_type.as_str().to_owned(),
                        size: document.bytes.len(),
                    })?
                );
            } else {
                println!(
                    "wrote {} ({} bytes, {})",
                    path.display(),
                    document.bytes.len(),
                    document.media_type.as_str()
                );
            }
        }
        None => {
            to_standard_output(&document, std::io::stdout().is_terminal())?;
            let mut out = tokio::io::stdout();
            out.write_all(&document.bytes).await?;
            out.flush().await?;
        }
    }
    Ok(Outcome::Done)
}

/// Whether the document may be written to standard output: bytes that are not text, and text
/// with a control character other than a tab or a line break (an escape sequence, for one), are
/// not written to a terminal, where they would be taken for commands to it.
fn to_standard_output(document: &Document, terminal: bool) -> Result<(), LocalRefusal> {
    if !terminal {
        return Ok(());
    }
    match classify(&document.media_type, &document.bytes) {
        Body::Text(text) if !text.chars().any(commands_a_terminal) => Ok(()),
        Body::Text(_) | Body::Binary(_) => Err(LocalRefusal::BinaryToTerminal),
    }
}

/// Whether a character of text can be taken by a terminal as part of a command to it: a control
/// character that is not a tab or a line break.
fn commands_a_terminal(c: char) -> bool {
    c.is_control() && !matches!(c, '\t' | '\n' | '\r')
}

/// Writes a file that is not there yet; one that is there is not touched.
async fn write_new(path: &Path, bytes: &[u8]) -> Result<(), CommandError> {
    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(LocalRefusal::OutputExists(path.to_path_buf()).into());
        }
        Err(error) => return Err(error.into()),
    };
    let written = async {
        file.write_all(bytes).await?;
        file.flush().await
    }
    .await;
    match written {
        Ok(()) => Ok(()),
        Err(error) => {
            // A file that is half written is taken away, so that what is there is what was
            // meant to be; when it cannot be, both failures are said.
            drop(file);
            match tokio::fs::remove_file(path).await {
                Ok(()) => Err(error.into()),
                Err(removal) => Err(std::io::Error::new(
                    error.kind(),
                    format!("{error}; and the partial file could not be removed: {removal}"),
                )
                .into()),
            }
        }
    }
}

async fn serve(connection: &Connection, args: McpArgs) -> Result<Outcome, CommandError> {
    let client = connect(connection).await?;
    let root = match args.root {
        Some(root) => root,
        None => std::env::current_dir()?,
    };
    // The token's file is not one of the files the tools may touch.
    let protected: Vec<PathBuf> = connection.token_file.iter().cloned().collect();
    mcp::serve(client, &root, &protected, args.read_only).await?;
    Ok(Outcome::Done)
}

/// Prints the result: the shape as JSON, or the text `describe` makes.
fn show<T: Serialize>(
    json: bool,
    value: &T,
    describe: impl FnOnce() -> String,
) -> Result<Outcome, CommandError> {
    if json {
        let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
        println!("{text}");
    } else {
        println!("{}", describe());
    }
    Ok(Outcome::Done)
}

/// Prints the report, and says by the outcome whether it needs attention. What does is the
/// report's own verdict, which the server wrote.
fn verdict(json: bool, report: &ReportDto) -> Result<Outcome, CommandError> {
    show(json, report, || describe_report(report))?;
    Ok(Outcome::Verdict(parse::verdict(report.verdict)))
}

fn describe_added(added: &AddedDto) -> String {
    let what = match added.bytes {
        BytesWriteDto::Written => "written",
        BytesWriteDto::AlreadyIntact => "already stored",
    };
    let note = match added.wrote {
        WroteDto::AdditionAndOrigin => "",
        WroteDto::OriginOnly => {
            " (only the origin was recorded: the media type and file name of this add were not)"
        }
    };
    format!("{}  {what}{note}", added.record.document)
}

fn describe_record(record: &RecordDto) -> String {
    let content = match &record.content {
        ContentDto::Absent => "absent: no add and no removal has been seen".to_owned(),
        ContentDto::Stored(added) => {
            let name = added
                .value
                .file_name
                .as_deref()
                .map_or(String::new(), |name| format!(", {name}"));
            format!(
                "stored ({} bytes, {}{name})",
                added.value.size, added.value.media_type
            )
        }
        ContentDto::Removed(removal) => format!("removed ({})", removal.removal.value),
        ContentDto::SetAside(note) => {
            format!("set aside (the bytes hashed to {})", note.set_aside.value)
        }
    };
    let mut text = format!("document: {}\ncontent: {content}\n", record.document);
    for link in &record.links {
        text.push_str(&format!("link: {link}\n"));
    }
    text.push_str(&format!("origins: {}\n", record.origins.len()));
    text.push_str(&format!(
        "completeness: {}",
        match record.completeness {
            docnook::api::CompletenessDto::Complete => "complete",
            docnook::api::CompletenessDto::Partial => "partial",
        }
    ));
    text
}

fn describe_removed(removed: &RemovedDto) -> String {
    match removed {
        RemovedDto::Removed { record } => format!("removed {}", record.document),
        RemovedDto::Completed { record } => {
            format!("finished an earlier removal of {}", record.document)
        }
        RemovedDto::NothingToRemove { record } => {
            format!("nothing to remove: {} is not stored", record.document)
        }
    }
}

fn describe_report(report: &ReportDto) -> String {
    let counts = &report.counts;
    let mut text = format!(
        "{} documents: {} healthy, {} size mismatch, {} unexpected, {} missing, {} not stored, {} corrupt, {} set aside tried, {} unchecked\n",
        counts.total,
        counts.healthy,
        counts.size_mismatch,
        counts.unexpected,
        counts.missing,
        counts.not_stored,
        counts.corrupt,
        counts.set_aside_tried,
        counts.unchecked
    );
    for line in &report.lines {
        match line {
            LineDto::Found {
                id,
                finding,
                completeness,
                ..
            } => {
                let found = match finding {
                    FindingDto::Healthy => None,
                    FindingDto::SizeMismatch { .. } => Some("size differs from the record"),
                    FindingDto::Unexpected { .. } => {
                        Some("bytes the record does not say are stored")
                    }
                    FindingDto::Corrupt { .. } => Some("corrupt"),
                    FindingDto::Missing { .. } => Some("missing"),
                    FindingDto::NotStored { .. } => Some("not stored"),
                };
                if let Some(found) = found {
                    text.push_str(&format!("{id}  {found}\n"));
                }
                if matches!(completeness, docnook::api::CompletenessDto::Partial) {
                    text.push_str(&format!("{id}  the record is partial\n"));
                }
            }
            LineDto::SetAsideTried { id, attempt, .. } => {
                let attempt = match attempt {
                    AttemptDto::Moved => "corrupt, set aside",
                    AttemptDto::MovedUnrecorded { .. } => {
                        "corrupt, moved, and the entry that says so was not written"
                    }
                    AttemptDto::Changed => "corrupt, but other bytes are there now; nothing moved",
                    AttemptDto::Gone => "corrupt, but nothing is there now; nothing moved",
                    AttemptDto::NotTried { .. } => "corrupt, not set aside: no entry could be made",
                    AttemptDto::Indeterminate { .. } => {
                        "corrupt, and the place failed while the bytes moved"
                    }
                };
                text.push_str(&format!("{id}  {attempt}\n"));
            }
            LineDto::Unchecked { id, error } => {
                let why = match error {
                    ItemErrorDto::Location { .. } => "the place failed",
                    ItemErrorDto::Digest => "the digest was not computed",
                    ItemErrorDto::Changing => "the entries kept changing",
                };
                text.push_str(&format!("{id}  not checked: {why}\n"));
            }
        }
    }
    text.push_str(match report.verdict {
        VerdictDto::Clean => "verdict: clean",
        VerdictDto::NeedsAttention => "verdict: needs attention",
    });
    text
}

#[cfg(test)]
mod tests {
    use docnook::domain::MediaType;

    use super::*;

    fn document(media_type: &str, bytes: &[u8]) -> Document {
        Document {
            media_type: MediaType::new(media_type).expect("a media type"),
            bytes: bytes.to_vec(),
        }
    }

    fn parse_args(args: &[&str]) -> Result<Cli, clap::Error> {
        parse_arguments(
            std::iter::once("docnook")
                .chain(args.iter().copied())
                .map(OsString::from),
        )
    }

    #[test]
    fn binary_is_not_written_to_a_terminal() {
        let pdf = document("application/pdf", b"%PDF");
        let text = document("text/plain", b"hello");
        let broken = document("text/plain", &[0xff, 0xfe]);
        assert!(matches!(
            to_standard_output(&pdf, true),
            Err(LocalRefusal::BinaryToTerminal)
        ));
        assert!(matches!(
            to_standard_output(&broken, true),
            Err(LocalRefusal::BinaryToTerminal)
        ));
        assert!(to_standard_output(&text, true).is_ok());
        assert!(to_standard_output(&document("text/plain", b"a\tb\r\nc\n"), true).is_ok());
        // Text that carries an escape sequence would be a command to the terminal.
        let escape = document("text/plain", b"\x1b]0;title\x07hello");
        assert!(matches!(
            to_standard_output(&escape, true),
            Err(LocalRefusal::BinaryToTerminal)
        ));
        // Where it is not a terminal (a pipe, a file), the bytes are the bytes.
        assert!(to_standard_output(&pdf, false).is_ok());
        assert!(to_standard_output(&broken, false).is_ok());
        assert!(to_standard_output(&escape, false).is_ok());
    }

    /// Whether the raw arguments ask for `--json`: exactly that token, after the program name
    /// and before the first `--`.
    #[test]
    fn which_arguments_ask_for_json() {
        let table: &[(&[&str], bool)] = &[
            (&["docnook", "--json", "list"], true),
            (&["docnook", "list", "--json"], true),
            (&["docnook", "--server", "x", "get", "--json", "id"], true),
            (&["docnook", "list", "--", "--json"], false),
            (&["docnook", "--", "--json"], false),
            (&["docnook", "list", "--json", "--", "x"], true),
            (&["docnook", "list"], false),
            (&["docnook"], false),
            (&["docnook", "--jsonx", "list"], false),
            (&["docnook", "--json=true", "list"], false),
            (&["docnook", "-json", "list"], false),
            // The program name is not an argument.
            (&["--json"], false),
        ];
        for (args, expected) in table {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert_eq!(wants_json(&args), *expected, "{args:?}");
        }
    }

    #[test]
    fn the_token_is_not_an_argument() {
        assert!(parse_args(&["--token", "x", "list"]).is_err());
        assert!(parse_args(&["list", "--token=x"]).is_err());
    }

    #[test]
    fn what_the_arguments_may_be() {
        let cases: &[(&[&str], bool)] = &[
            (&["list"], true),
            (&["--server", "https://example.org", "list"], true),
            (&["list", "--server", "https://example.org", "--json"], true),
            (&["add", "f.txt"], true),
            (
                &["add", "f.txt", "--media-type", "text/plain", "by-hand"],
                true,
            ),
            (
                &[
                    "add",
                    "f.txt",
                    "fetched",
                    "--url",
                    "https://example.org/a",
                    "--retrieved-at",
                    "1",
                ],
                true,
            ),
            (
                &["add", "f.txt", "fetched", "--url", "https://example.org/a"],
                false,
            ),
            (
                &[
                    "add",
                    "f.txt",
                    "derived",
                    "--from",
                    "sha256:0",
                    "--tool",
                    "t",
                    "--version",
                    "1",
                ],
                true,
            ),
            (
                &["add", "f.txt", "derived", "--from", "x", "--tool", "t"],
                false,
            ),
            (&["add"], false),
            (&["get", "sha256:0", "-o", "out"], true),
            (&["get"], false),
            (&["remove", "sha256:0"], false),
            (&["remove", "sha256:0", "--reason", "r"], true),
            (&["verify", "sample", "--part", "0", "--of", "4"], true),
            // `--part` and `--of` are the arguments of `sample` and of nothing else, and
            // `sample` has both.
            (&["verify", "--part", "0"], false),
            (&["verify", "sample"], false),
            (&["verify", "sample", "--part", "0"], false),
            (&["verify", "sample", "--of", "4"], false),
            (&["verify", "content", "--part", "0", "--of", "2"], false),
            (&["verify", "--level", "content"], false),
            (&["set-aside"], true),
            (&["set-aside", "content"], true),
            (&["mcp", "--read-only", "--root", "."], true),
            (&["digest", "f"], true),
            (&["no-such-command"], false),
        ];
        for (args, accepted) in cases {
            assert_eq!(parse_args(args).is_ok(), *accepted, "{args:?}");
        }
    }

    #[test]
    fn the_levels_the_arguments_name() {
        let named = |args: &[&str]| match parse_args(args).expect("parses").command {
            Command::Verify(levels) => level(&levels),
            other => panic!("not a verify: {other:?}"),
        };
        assert_eq!(named(&["verify"]).expect("a level"), Level::Exists);
        assert_eq!(
            named(&["verify", "exists"]).expect("a level"),
            Level::Exists
        );
        assert_eq!(
            named(&["verify", "content"]).expect("a level"),
            Level::Content
        );
        assert!(matches!(
            named(&["verify", "sample", "--part", "1", "--of", "4"]),
            Ok(Level::Sample(_))
        ));
        // A sample that is not one part of one or more is refused by the one reading of a level.
        assert!(named(&["verify", "sample", "--part", "4", "--of", "4"]).is_err());
        assert!(named(&["verify", "sample", "--part", "0", "--of", "0"]).is_err());
    }

    #[test]
    fn help_lists_the_exit_codes() {
        let error = parse_args(&["--help"]).expect_err("help is an answer");
        let text = error.to_string();
        assert!(text.contains(&Exit::table()), "{text}");
    }
}
