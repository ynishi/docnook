//! The `docnook` command: parses arguments, calls the library,
//! prints the result. It is built only with the `cli` feature (on by default).
//!
//! The argument parser's definition is the only description of the commands:
//! help, the command list and validation come from it, not from a second
//! hand-kept table. Structured input is read from a file argument, not pasted
//! into the command line.
//!
//! A long-running process of the same user (the MCP server over standard
//! input and output) is a subcommand of this command. The service that is
//! hosted for others is a package of its own, `docnook-server`, with its own
//! binary.

fn main() {}
