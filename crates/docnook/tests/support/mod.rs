//! What the tests of the client, of the command and of the MCP server share: a server of
//! `docnook-server` in this process, over memory, on a port of the machine itself, with
//! tokens of throwaway values; and a server that answers with what the test says.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use docnook::client::{Client, ServerUrl, Token};
use docnook::infra::MemoryLocation;
use docnook_server::budget::Budget;
use docnook_server::http::{self, AppState};
use docnook_server::places::{AnyLocation, Space, SpaceLibrary};
use docnook_server::tokens::{TokenTable, Tokens, digest_of};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// A token of the space `alpha` that may delete.
pub const ALICE: &str = "alice-token-0000000000000000000000000000000";
/// A token of the space `alpha` that may not delete.
pub const READER: &str = "reader-token-000000000000000000000000000000";
/// A token of the space `beta` that may delete.
pub const BOB: &str = "bob-token-00000000000000000000000000000000000";

/// A server of `docnook-server` over memory, running in this process until it is dropped.
pub struct TestServer {
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl TestServer {
    /// A server that takes bodies of up to 8 MiB.
    pub async fn start() -> Self {
        Self::start_limited(8 * 1024 * 1024).await
    }

    /// A server that takes bodies of up to `body_limit` bytes.
    pub async fn start_limited(body_limit: u64) -> Self {
        let budget = Arc::new(Budget::new(64 * 1024 * 1024, Duration::from_millis(100)));
        let space = |name: &str| {
            SpaceLibrary::over(
                Space::new(name).expect("a valid space"),
                AnyLocation::Memory(MemoryLocation::new()),
                Arc::clone(&budget),
            )
        };
        let rows = [
            (ALICE, "alpha", "alice", "allowed"),
            (READER, "alpha", "reader", "denied"),
            (BOB, "beta", "bob", "allowed"),
        ];
        let text: String = rows
            .iter()
            .map(|(token, space, actor, delete)| {
                format!(
                    "[[token]]\ndigest = \"{}\"\nspace = \"{space}\"\nactor = \"{actor}\"\ndelete = \"{delete}\"\n",
                    digest_of(token.as_bytes())
                )
            })
            .collect();
        let table = TokenTable::parse(&text).expect("a valid table");
        let tokens = Tokens::build(table, vec![space("alpha"), space("beta")])
            .expect("every space has a place");
        let router = http::router(
            AppState::new(
                tokens,
                Arc::clone(&budget),
                body_limit,
                Duration::from_secs(30),
            ),
            Duration::from_secs(30),
            Duration::from_secs(30),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("an address");
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let served = http::serve(
                listener,
                router,
                async move {
                    // The sender being dropped is as good a signal as it being used.
                    drop(stopped.await);
                },
                Duration::from_secs(1),
                Duration::from_secs(10),
            )
            .await;
            assert!(served.is_ok(), "the server failed: {served:?}");
        });
        Self {
            address,
            stop: Some(stop),
            task: Some(task),
        }
    }

    /// The address of the server, as the text a person gives.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// A client of this server that sends `token`.
    pub fn client(&self, token: &str) -> Client {
        Client::new(
            ServerUrl::parse(&self.url()).expect("a loopback address"),
            Token::new(token).expect("a token"),
        )
        .expect("a client")
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            // The task may have ended already, which leaves nobody to tell.
            match stop.send(()) {
                Ok(()) | Err(()) => {}
            }
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A server that answers each request with the next of the answers it was given, as the
/// bytes of an HTTP/1.1 response, and keeps what it was asked.
pub struct Canned {
    address: SocketAddr,
    heads: tokio::sync::mpsc::UnboundedReceiver<String>,
    task: JoinHandle<()>,
}

impl Canned {
    /// A server that gives `answers` in turn, one for each connection. An answer may be only
    /// a head, and the connection is then held open.
    pub async fn with(answers: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("an address");
        let (sender, heads) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            for answer in answers {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                // What came after the head (the body of a request) is not kept.
                let head = String::from_utf8_lossy(&request).into_owned();
                if sender.send(head).is_err() {
                    return;
                }
                if stream.write_all(&answer).await.is_err() {
                    return;
                }
                // The connection is held open for a while, as a server that has more to say
                // would hold it, so that a client that reads on finds out by waiting.
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        Self {
            address,
            heads,
            task,
        }
    }

    /// The address the server listens on.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// A client of this server.
    pub fn client(&self) -> Client {
        Client::new(
            ServerUrl::parse(&format!("http://{}", self.address)).expect("a loopback address"),
            Token::new("throwaway-token-canned").expect("a token"),
        )
        .expect("a client")
    }

    /// The head of the next request that came in, if one did.
    pub async fn next_head(&mut self) -> Option<String> {
        tokio::time::timeout(Duration::from_millis(500), self.heads.recv())
            .await
            .unwrap_or_default()
    }
}

impl Drop for Canned {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// An HTTP/1.1 answer: status line, headers, and the body as it is.
pub fn answer(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("HTTP/1.1 {status}\r\n").into_bytes();
    for (name, value) in headers {
        bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(body);
    bytes
}

/// An answer to a get that has the bytes: with `Content-Length` when it is given.
pub fn bytes_answer(media_type: &str, length: Option<usize>, body: &[u8]) -> Vec<u8> {
    let length = length.map(|length| length.to_string());
    let mut headers = vec![("Content-Type", media_type)];
    if let Some(length) = &length {
        headers.push(("Content-Length", length));
    }
    answer("200 OK", &headers, body)
}

/// A temporary directory with a token file in it that only its owner can read.
pub async fn token_file(directory: &std::path::Path, token: &str) -> std::path::PathBuf {
    let path = directory.join("token");
    tokio::fs::write(&path, format!("{token}\n"))
        .await
        .expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .await
            .expect("permissions");
    }
    path
}
