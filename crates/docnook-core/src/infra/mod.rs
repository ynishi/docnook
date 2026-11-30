//! Adapters: the ports of [`crate::app`] implemented with real I/O (object
//! storage, files, the network, the clock).
//!
//! The outside world's formats and errors are translated here, at the edge,
//! so that nothing past this layer sees them. An adapter that grows large
//! moves to a crate of its own.
//!
//! - [`MemoryLocation`] is a [`Location`](crate::app::Location) kept in memory,
//!   a stand-in for a place that stores things and not a production location.
//! - [`SystemClock`] is the [`Clock`](crate::app::Clock) of the machine.
//! - [`BlockingDigester`] is the [`Digester`](crate::app::Digester) that runs
//!   the hash on a tokio thread set aside for blocking work. This is the one
//!   place the core names the runtime, which is why `tokio` is a dependency of
//!   the crate; [`crate::app`] and [`crate::domain`] may not use it.

mod clock;
mod digest;
mod memory;

pub use clock::SystemClock;
pub use digest::BlockingDigester;
pub use memory::MemoryLocation;
