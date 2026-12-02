//! The `docnook` command: parses arguments, calls the client of the server, prints the
//! result. It is built only with the `cli` feature (on by default).
//!
//! The argument parser's definition is the only description of the commands: help, the
//! command list and validation come from it, not from a second hand-kept table. Structured
//! input is read from a file argument, not pasted into the command line.
//!
//! A long-running process of the same user (the MCP server over standard input and
//! output) is a subcommand of this command. The service that is hosted for others is a
//! package of its own, `docnook-server`, with its own binary.
//!
//! - `cli`: the arguments and what each command does.
//! - `exit`: how a command ends, and the one mapping from that to the exit code.
//! - `mcp`: the MCP server, its tools and the directory its file tools work in.
//!
//! The use of the command is the "Command line" section of the crate doc of `docnook`.

mod cli;
mod exit;
mod mcp;

use exit::Exit;

#[tokio::main]
async fn main() -> Exit {
    let outcome = cli::run(std::env::args_os()).await;
    Exit::from(&outcome)
}
