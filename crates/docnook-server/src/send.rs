//! The body of a response that holds counted memory, and the time it may take to be
//! sent: [`Bounded`].
//!
//! The bytes a get answers with are counted against the memory budget by the permit
//! they carry (see [`crate::budget`]). A client that reads slowly, or not at all,
//! would hold that memory for as long as it likes, and with enough of them the server
//! would answer every other request with `busy`. A body is therefore given a time to
//! be sent, `DOCNOOK_SEND_TIMEOUT_SECS`.
//!
//! ```text
//! Bounded::new(bytes, limit)      bytes: the counted ones, with their permit
//!   timer task  sleep(limit) --> drops the bytes (the permit goes back) --> the body is over
//!   poll_frame  a copy of the next 64 KiB of the bytes, handed to the connection
//!               the last one handed over drops the bytes (the permit goes back)
//!               after the limit: an error, and the connection is dropped
//!               (when the connection next asks for a piece; see # Errors)
//! ```
//!
//! What the connection holds is a copy, never the counted bytes: a connection keeps
//! what it was given until the client has read it, and a stalled client is not asked
//! for anything, so a body that only handed the bytes on could not take them back. A
//! copy is made in pieces of 64 KiB, and the connection asks for the next one only
//! while its write buffer has room (hyper's, about 400 KiB, so some seven pieces), so
//! what it holds is not counted and does not grow with the document. The price is one copy of
//! each body sent. The timer is a task of its own for the same reason: it does not
//! wait to be polled by a connection that is not asking.
//!
//! # A connection that stops being written to
//!
//! A client that has stopped reading altogether is not asked for anything: the
//! connection's HTTP stack asks the body for a piece only while its write buffer has
//! room, and a stalled client leaves it full. The counted bytes still go back at the
//! limit, but the connection would stay open, holding what was buffered for it, until
//! the client closed it. [`Stalls`] wraps what the server accepts so that a write that
//! stays pending, with no progress, for as long as the limit fails with
//! [`std::io::ErrorKind::TimedOut`], which ends the connection and drops the body
//! with it. The clock of a write is restarted by every write that makes progress, so
//! a client that reads slowly but reads is not cut off by it (the time of the whole
//! body is [`Bounded`]'s); a connection that is waiting for the next request has no
//! write pending and is not timed.
//!
//! ```text
//! TcpListener ──> Stalls { limit } ──accept──> Guarded<TcpStream>
//!                                               poll_write / flush / shutdown:
//!                                                 Ready      -> the clock is stopped
//!                                                 Pending    -> the clock runs; over the limit: Err(TimedOut)
//! ```
//!
//! # Errors
//!
//! [`SendTimedOut`] is what the body ends with when the limit is over before it was
//! all handed over. The server's HTTP stack closes the connection the next time it
//! asks the body for a piece, and the client sees a body that ends short of its
//! `Content-Length`. A connection whose client does not read at all is ended by
//! [`Guarded`] with an [`std::io::Error`] of kind `TimedOut`.

use std::future::Future;
use std::io::{self, IoSlice};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::JoinHandle;
use tokio::time::Sleep;

/// How many bytes one frame of the body holds.
const PIECE: usize = 64 * 1024;

/// The body was not sent within the time it may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("the body was not sent within the time the server allows")]
pub struct SendTimedOut;

/// A body of bytes that are counted, to be sent within a time. See the module doc.
#[derive(Debug)]
pub struct Bounded {
    left: Arc<Mutex<Option<Bytes>>>,
    length: usize,
    offset: usize,
    timer: JoinHandle<()>,
}

impl Bounded {
    /// A body of `bytes` that has `limit` to be sent.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime, which has to run its timer (`tokio::spawn`).
    #[must_use]
    pub fn new(bytes: Bytes, limit: Duration) -> Self {
        let length = bytes.len();
        let left = Arc::new(Mutex::new(Some(bytes)));
        let held = Arc::clone(&left);
        let timer = tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            let unsent = held.lock().unwrap_or_else(PoisonError::into_inner).take();
            if unsent.is_some() {
                tracing::warn!(
                    "a response body was not sent in time; its bytes are let go, and its connection is dropped when it next asks for them"
                );
            }
        });
        Self {
            left,
            length,
            offset: 0,
            timer,
        }
    }
}

impl Drop for Bounded {
    fn drop(&mut self) {
        self.timer.abort();
        // The timer task is dropped when the runtime next runs it, not here, so what
        // it shares is let go now: the counted bytes go back as the body is dropped.
        let unsent = self
            .left
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(unsent);
    }
}

impl Body for Bounded {
    type Data = Bytes;
    type Error = SendTimedOut;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, SendTimedOut>>> {
        let this = &mut *self;
        if this.offset >= this.length {
            return Poll::Ready(None);
        }
        let mut left = this.left.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(bytes) = left.as_ref() else {
            return Poll::Ready(Some(Err(SendTimedOut)));
        };
        let end = (this.offset + PIECE).min(this.length);
        let piece = Bytes::copy_from_slice(&bytes[this.offset..end]);
        this.offset = end;
        if end == this.length {
            // All of it has been handed over: what is counted is let go.
            left.take();
            this.timer.abort();
        }
        Poll::Ready(Some(Ok(Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.offset >= self.length
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(u64::try_from(self.length - self.offset).unwrap_or(u64::MAX))
    }
}

/// A listener whose connections fail a write that makes no progress for `limit`.
#[derive(Debug)]
pub struct Stalls<L> {
    inner: L,
    limit: Duration,
}

impl<L> Stalls<L> {
    /// Wraps `inner`, so that what it accepts is a [`Guarded`] with `limit`.
    #[must_use]
    pub fn new(inner: L, limit: Duration) -> Self {
        Self { inner, limit }
    }
}

impl<L: Listener> Listener for Stalls<L> {
    type Io = Guarded<L::Io>;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (io, address) = self.inner.accept().await;
        (Guarded::new(io, self.limit), address)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// A connection that fails a write which stays pending, with no progress, for the
/// limit. Reads are the connection's own.
#[derive(Debug)]
pub struct Guarded<T> {
    inner: T,
    limit: Duration,
    /// The clock of the write that is pending now, when one is.
    stalled: Option<Pin<Box<Sleep>>>,
}

impl<T> Guarded<T> {
    fn new(inner: T, limit: Duration) -> Self {
        Self {
            inner,
            limit,
            stalled: None,
        }
    }

    /// What a write that did not finish comes to: pending while the clock runs, an
    /// error once it is over. The clock starts with the first write that is pending
    /// and is polled with it, so that the connection is woken when it is over.
    fn pending<R>(&mut self, context: &mut Context<'_>) -> Poll<io::Result<R>> {
        let limit = self.limit;
        let clock = self
            .stalled
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
        match clock.as_mut().poll(context) {
            Poll::Ready(()) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the client did not read what was written to it in time",
            ))),
            Poll::Pending => Poll::Pending,
        }
    }

    /// A write that finished, or failed: its clock is stopped.
    fn done<R>(&mut self, result: Poll<io::Result<R>>) -> Poll<io::Result<R>> {
        if result.is_ready() {
            self.stalled = None;
        }
        result
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Guarded<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(context, buffer)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Guarded<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(context, buffer);
        match self.done(result) {
            Poll::Pending => self.pending(context),
            ready => ready,
        }
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffers: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write_vectored(context, buffers);
        match self.done(result) {
            Poll::Pending => self.pending(context),
            ready => ready,
        }
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(context);
        match self.done(result) {
            Poll::Pending => self.pending(context),
            ready => ready,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_shutdown(context);
        match self.done(result) {
            Poll::Pending => self.pending(context),
            ready => ready,
        }
    }
}
