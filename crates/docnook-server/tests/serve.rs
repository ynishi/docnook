//! `http::serve`: it returns when it has been told to stop and the running requests
//! are done, it does not wait for them longer than the grace, and it closes the
//! connection of a client that stops reading.

mod support;

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::serve::Listener;
use docnook_server::http;
use support::{ALICE, Options, add, id_of, plain};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::oneshot;

type Running = (
    SocketAddr,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<io::Result<()>>,
);

/// A listener whose connections are counted while they are open, so that a test can
/// see the server close one.
struct Counting {
    inner: TcpListener,
    open: Arc<AtomicUsize>,
}

struct Counted {
    inner: TcpStream,
    open: Arc<AtomicUsize>,
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Listener for Counting {
    type Io = Counted;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Counted, SocketAddr) {
        loop {
            if let Ok((inner, address)) = self.inner.accept().await {
                self.open.fetch_add(1, Ordering::SeqCst);
                let open = Arc::clone(&self.open);
                return (Counted { inner, open }, address);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(context, buffer)
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(context, buffer)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(context, buffers)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

async fn serving<L>(
    listener: L,
    address: SocketAddr,
    router: Router,
    grace: Duration,
    stall_limit: Duration,
) -> Running
where
    L: Listener<Addr = SocketAddr>,
{
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(http::serve(
        listener,
        router,
        async move {
            stopped.await.unwrap_or_default();
        },
        grace,
        stall_limit,
    ));
    (address, stop, server)
}

async fn listening(grace: Duration) -> Running {
    let (router, _) = plain(Options::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    serving(listener, address, router, grace, Duration::from_secs(30)).await
}

#[tokio::test]
async fn a_server_with_no_request_running_stops_at_once_and_has_answered_before() {
    let (address, stop, server) = listening(Duration::from_secs(30)).await;

    let mut connection = TcpStream::connect(address).await.expect("connected");
    connection
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
        .await
        .expect("sent");
    let mut answer = String::new();
    connection.read_to_string(&mut answer).await.expect("read");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("ok"), "{answer}");

    let told = Instant::now();
    stop.send(()).expect("the server is listening for it");
    let ended = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("it stops")
        .expect("the task");
    assert!(ended.is_ok());
    assert!(told.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_request_that_is_still_running_is_waited_for_no_longer_than_the_grace() {
    let grace = Duration::from_millis(400);
    let (address, stop, server) = listening(grace).await;

    // A request whose body has begun and does not end.
    let mut connection = TcpStream::connect(address).await.expect("connected");
    let head = format!(
        "POST /v1/documents/{}?size=10&media_type=text/plain HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {ALICE}\r\nContent-Length: 10\r\n\r\nabc",
        id_of(b"0123456789")
    );
    connection.write_all(head.as_bytes()).await.expect("sent");
    tokio::time::sleep(Duration::from_millis(150)).await;

    let told = Instant::now();
    stop.send(()).expect("the server is listening for it");
    let ended = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("it stops")
        .expect("the task");
    assert!(ended.is_ok());
    let waited = told.elapsed();
    assert!(waited >= grace - Duration::from_millis(50), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    drop(connection);
}

#[tokio::test]
async fn a_client_that_never_reads_a_large_answer_has_its_connection_closed_after_the_limit() {
    let limit = Duration::from_millis(300);
    let options = Options {
        budget_bytes: 128 * 1024 * 1024,
        body_limit: 32 * 1024 * 1024,
        send_timeout: limit,
        ..Options::default()
    };
    let (router, budget) = plain(options);
    // More than a socket on this machine holds between the server and a client that
    // does not read.
    let document = vec![7_u8; 16 * 1024 * 1024];
    add(&router, ALICE, &document).await;
    assert_eq!(budget.available(), 128 * 1024 * 1024);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("an address");
    let open = Arc::new(AtomicUsize::new(0));
    let counting = Counting {
        inner: listener,
        open: Arc::clone(&open),
    };
    let (_, stop, server) =
        serving(counting, address, router, Duration::from_secs(60), limit).await;

    let socket = TcpSocket::new_v4().expect("a socket");
    socket.set_recv_buffer_size(4096).expect("a small buffer");
    let mut client = socket.connect(address).await.expect("connected");
    let request = format!(
        "GET /v1/documents/{} HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {ALICE}\r\n\r\n",
        id_of(&document)
    );
    client.write_all(request.as_bytes()).await.expect("sent");

    // The server has the connection, and is writing to a client that reads nothing.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(open.load(Ordering::SeqCst), 1);
    assert!(budget.available() < 128 * 1024 * 1024);

    // The client goes on reading nothing for several times the limit, and the server
    // closes the connection on its own, with nothing told to stop and nothing woken:
    // what the answer counted is back, and the connection is gone.
    tokio::time::sleep(limit * 6).await;
    assert_eq!(
        open.load(Ordering::SeqCst),
        0,
        "the connection is still open"
    );
    assert_eq!(budget.available(), 128 * 1024 * 1024);

    // So the server is done at once when told to stop, with a grace of a minute.
    let told = Instant::now();
    stop.send(()).expect("the server is listening for it");
    let ended = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("no connection is left to wait for")
        .expect("the task");
    assert!(ended.is_ok());
    assert!(told.elapsed() < Duration::from_secs(10));

    // What the client then reads is cut short of the document.
    let mut received = 0;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        match tokio::time::timeout(Duration::from_secs(10), client.read(&mut buffer)).await {
            Ok(Ok(0) | Err(_)) => break,
            Ok(Ok(read)) => received += read,
            Err(_) => panic!("the connection was left open"),
        }
    }
    assert!(received < document.len(), "{received}");
}
