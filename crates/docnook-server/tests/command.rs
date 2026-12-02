//! The `docnook-server` command: its subcommand, its exit codes, and a run from the
//! environment to a signal. The binary is the one cargo built for these tests.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_docnook-server");
const TOKEN: &str = "command-token-0000000000000000000000000000000";

fn command() -> Command {
    let mut command = Command::new(BINARY);
    for name in [
        "DOCNOOK_STORE",
        "DOCNOOK_TOKENS",
        "DOCNOOK_BIND",
        "RUST_LOG",
    ] {
        command.env_remove(name);
    }
    command
}

#[test]
fn token_digest_prints_the_line_for_the_table() {
    let mut child = command()
        .arg("token-digest")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("started");
    child
        .stdin
        .take()
        .expect("a pipe")
        .write_all(b"abc\n")
        .expect("written");
    let output = child.wait_with_output().expect("finished");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
    );
}

#[test]
fn an_argument_it_does_not_know_is_exit_code_2() {
    for arguments in [&["serve"][..], &["token-digest", "extra"]] {
        let output = command().args(arguments).output().expect("ran");
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
    }
}

#[test]
fn a_configuration_that_is_wrong_is_exit_code_1_and_the_message_names_the_variable() {
    let output = command().output().expect("ran");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("DOCNOOK_STORE"));

    let output = command()
        .env("DOCNOOK_STORE", "memory")
        .env("DOCNOOK_TOKENS", "/there/is/no/such/table.toml")
        .output()
        .expect("ran");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("token table"));
}

#[test]
fn a_log_filter_that_is_set_and_is_not_one_is_exit_code_1_and_not_the_default() {
    for filter in ["docnook_server=not-a-level", "[unclosed", "info,=bad"] {
        let output = command()
            .env("RUST_LOG", filter)
            .arg("token-digest")
            .output()
            .expect("ran");
        assert_eq!(output.status.code(), Some(1), "{filter}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains("RUST_LOG"), "{said}");
        // Nothing of the command ran: it did not print a digest.
        assert!(output.stdout.is_empty(), "{filter}");
    }
    // Unset, and empty, it is the default, and a filter that is one is taken.
    for filter in [
        None,
        Some(""),
        Some("warn"),
        Some("docnook_server=debug,info"),
    ] {
        let mut command = command();
        if let Some(filter) = filter {
            command.env("RUST_LOG", filter);
        }
        let output = command.arg("token-digest").output().expect("ran");
        assert_eq!(output.status.code(), Some(0), "{filter:?}");
    }
}

fn get(address: std::net::SocketAddr, path: &str, token: Option<&str>) -> Option<String> {
    let mut stream = TcpStream::connect(address).ok()?;
    let authorization = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    stream
        .write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: test\r\n{authorization}Connection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    Some(answer)
}

#[tokio::test]
async fn it_starts_from_the_environment_answers_and_stops_on_a_signal_with_exit_code_0() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let table = directory.join("command-tokens.toml");
    let digest = {
        let mut child = command()
            .arg("token-digest")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("started");
        child
            .stdin
            .take()
            .expect("a pipe")
            .write_all(TOKEN.as_bytes())
            .expect("written");
        let output = child.wait_with_output().expect("finished");
        String::from_utf8(output.stdout)
            .expect("text")
            .trim()
            .to_owned()
    };
    tokio::fs::write(
        &table,
        format!(
            "[[token]]\ndigest = \"{digest}\"\nspace = \"team\"\nactor = \"ci\"\ndelete = \"denied\"\n"
        ),
    )
    .await
    .expect("a table");

    // A port that was free a moment ago.
    let address = {
        let probe = TcpListener::bind("127.0.0.1:0").expect("a port");
        probe.local_addr().expect("an address")
    };
    let mut child = command()
        .env("DOCNOOK_STORE", "memory")
        .env("DOCNOOK_TOKENS", &table)
        .env("DOCNOOK_BIND", address.to_string())
        .env("DOCNOOK_SHUTDOWN_GRACE_SECS", "5")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("started");

    let started = Instant::now();
    let health = loop {
        if let Some(answer) = get(address, "/healthz", None)
            && answer.starts_with("HTTP/1.1 200")
        {
            break answer;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the server did not come up"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(health.ends_with("ok"), "{health}");

    let listed = get(address, "/v1/documents", Some(TOKEN)).expect("answered");
    assert!(listed.starts_with("HTTP/1.1 200"), "{listed}");
    assert!(listed.contains("\"documents\":[]"), "{listed}");
    let refused = get(address, "/v1/documents", None).expect("answered");
    assert!(refused.starts_with("HTTP/1.1 401"), "{refused}");

    let signalled = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill ran");
    assert!(signalled.success());
    let ended = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("waited") {
            break status;
        }
        assert!(
            ended.elapsed() < Duration::from_secs(20),
            "the server did not stop"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(status.code(), Some(0));
}
