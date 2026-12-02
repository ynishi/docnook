//! Core (SDK) of docnook: A thin hosted store for reference material: any file, kept unchanged and addressed by SHA-256, for coding agents over MCP
//!
//! The words and the rules of the model are stated in `docnook::model`, in the
//! umbrella crate. This crate holds the code, and the docs of its modules say
//! how each part of the model is carried out.
//!
//! Three layers, inner to outer. `arch-lint.toml` at the workspace root states
//! them, and `cargo test` (`tests/architecture.rs`) fails when code breaks them.
//!
//! - [`domain`]: the types of the problem and the rules of their values. Pure: no file system,
//!   process, environment, network, clock or randomness. Those come in as values.
//! - [`app`]: the use cases, and the ports (traits) they need from the outside
//!   world. Also free of direct I/O.
//! - [`infra`]: adapters that implement the ports with real I/O.
//!
//! # Features
//!
//! - `api` (off by default): the module `api`, the JSON shapes of the values that
//!   cross a network boundary, and the one mapping each way between them and
//!   [`domain`] and [`app`]. It is a layer beside [`infra`], not above it: it uses
//!   [`app`] and [`domain`] and never [`infra`], and [`infra`] never uses it.
//!   The features exist so that a library user does not build serde; the server
//!   (`docnook-server`) and a client of its HTTP surface turn it on.
#![warn(missing_docs)]

#[cfg(feature = "api")]
pub mod api;
pub mod app;
pub mod domain;
pub mod infra;
