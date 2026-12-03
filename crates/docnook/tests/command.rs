//! The `docnook` command, run as a process against a server of `docnook-server` in this
//! process: what it prints, what it writes, and the exit code of each kind of ending.
#![cfg(feature = "cli")]

mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use docnook::api::{CountsDto, ErrorDto, LevelDto, ReportDto, VerdictDto};
use docnook::client::{Meta, Upload};
use support::{ALICE, Canned, READER, TestServer, answer, token_file};
use tokio::process::Command;

/// The command, with nothing of the environment of the test in its own.
fn docnook() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_docnook"));
    command.env_clear().kill_on_drop(true);
    command
}

/// What the command did.
struct Ran {
    code: i32,
    out: Vec<u8>,
    err: String,
}

impl Ran {
    fn of(output: Output) -> Self {
        Self {
            code: output.status.code().expect("it ended with a code"),
            out: output.stdout,
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// The command against `url` with the token in `token`.
async fn run(url: &str, token: &Path, args: &[&str]) -> Ran {
    let output = docnook()
        .args(["--server", url, "--token-file"])
        .arg(token)
        .args(args)
        .output()
        .await
        .expect("it ran");
    Ran::of(output)
}

struct Setup {
    server: TestServer,
    directory: tempfile::TempDir,
    alice: PathBuf,
    reader: PathBuf,
}

async fn setup() -> Setup {
    let server = TestServer::start().await;
    let directory = tempfile::tempdir().expect("a directory");
    let alice_dir = directory.path().join("alice");
    let reader_dir = directory.path().join("reader");
    tokio::fs::create_dir(&alice_dir)
        .await
        .expect("a directory");
    tokio::fs::create_dir(&reader_dir)
        .await
        .expect("a directory");
    let alice = token_file(&alice_dir, ALICE).await;
    let reader = token_file(&reader_dir, READER).await;
    Setup {
        server,
        directory,
        alice,
        reader,
    }
}

async fn file(directory: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = directory.join(name);
    tokio::fs::write(&path, bytes).await.expect("written");
    path
}

#[tokio::test]
async fn a_file_is_added_and_comes_back_byte_for_byte() {
    let setup = setup().await;
    let url = setup.server.url();
    let bytes: Vec<u8> = (0..=255u8).collect();
    let source = file(setup.directory.path(), "all-bytes.bin", &bytes).await;

    let added = run(
        &url,
        &setup.alice,
        &["add", source.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(added.code, 0, "{}", added.err);
    let id = added
        .text()
        .split_whitespace()
        .next()
        .expect("an id")
        .to_owned();
    assert!(id.starts_with("sha256:"), "{id}");
    assert!(added.text().contains("written"));

    // `digest` says the same, and asks no server (it has no address and no token).
    let digest = docnook()
        .args(["digest", source.to_str().expect("utf-8")])
        .output()
        .await
        .expect("it ran");
    assert_eq!(Ran::of(digest).text().trim(), id);

    // The bytes come back as they went in, on standard output and in a new file.
    let got = run(&url, &setup.alice, &["get", &id]).await;
    assert_eq!(got.code, 0, "{}", got.err);
    assert_eq!(got.out, bytes);
    let target = setup.directory.path().join("copy.bin");
    let wrote = run(
        &url,
        &setup.alice,
        &["get", &id, "-o", target.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(wrote.code, 0, "{}", wrote.err);
    assert_eq!(tokio::fs::read(&target).await.expect("read"), bytes);

    // A file that is there is not written over.
    let again = run(
        &url,
        &setup.alice,
        &["get", &id, "-o", target.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(again.code, 2, "{}", again.err);
    assert!(again.err.contains("already exists"), "{}", again.err);
    assert_eq!(tokio::fs::read(&target).await.expect("read"), bytes);
}

#[tokio::test]
async fn the_origin_and_the_media_type_are_what_the_arguments_say() {
    let setup = setup().await;
    let url = setup.server.url();
    let source = file(setup.directory.path(), "page.html", b"<p>saved</p>").await;
    let path = source.to_str().expect("utf-8");

    let added = run(
        &url,
        &setup.alice,
        &[
            "add",
            path,
            "--media-type",
            "text/html",
            "--file-name",
            "saved.html",
            "--json",
            "fetched",
            "--url",
            "https://example.org/page",
            "--retrieved-at",
            "1700000000000",
        ],
    )
    .await;
    assert_eq!(added.code, 0, "{}", added.err);
    let shape: serde_json::Value = serde_json::from_slice(&added.out).expect("JSON");
    assert_eq!(shape["bytes"], "written");
    let record = &shape["record"];
    assert_eq!(record["content"]["kind"], "stored");
    assert_eq!(record["content"]["value"]["media_type"], "text/html");
    assert_eq!(record["content"]["value"]["file_name"], "saved.html");
    assert_eq!(record["origins"][0]["value"]["kind"], "fetched");
    assert_eq!(
        record["origins"][0]["value"]["url"],
        "https://example.org/page"
    );
    assert_eq!(
        record["origins"][0]["value"]["retrieved_at"],
        1_700_000_000_000_i64
    );

    // A media type with a parameter is refused before anything is sent: a call that is wrong.
    let wrong = run(
        &url,
        &setup.alice,
        &["add", path, "--media-type", "text/html; charset=utf-8"],
    )
    .await;
    assert_eq!(wrong.code, 2, "{}", wrong.err);
}

#[tokio::test]
async fn record_list_link_unlink_remove_and_verify() {
    let setup = setup().await;
    let url = setup.server.url();
    let source = file(setup.directory.path(), "a.txt", b"a document").await;
    let added = run(
        &url,
        &setup.alice,
        &["add", source.to_str().expect("utf-8")],
    )
    .await;
    let id = added
        .text()
        .split_whitespace()
        .next()
        .expect("an id")
        .to_owned();

    // `--ids` is what `list` printed before there were lines: the ids, a line each.
    let list = run(&url, &setup.alice, &["list", "--ids"]).await;
    assert_eq!((list.code, list.text().trim()), (0, id.as_str()));
    let json = run(&url, &setup.alice, &["list", "--ids", "--json"]).await;
    let shape: serde_json::Value = serde_json::from_slice(&json.out).expect("JSON");
    assert_eq!(shape["documents"][0], id);
    // Without it, a line a document: id, state, size, media type and file name.
    let lines = run(&url, &setup.alice, &["list"]).await;
    assert_eq!(lines.code, 0, "{}", lines.err);
    assert_eq!(
        lines.text(),
        format!("{id}\tstored\t10\tapplication/octet-stream\ta.txt\n")
    );
    let summaries = run(&url, &setup.alice, &["list", "--json"]).await;
    let shape: serde_json::Value = serde_json::from_slice(&summaries.out).expect("JSON");
    assert_eq!(shape["summaries"][0]["document"], id);
    assert_eq!(shape["summaries"][0]["content"]["kind"], "stored");
    assert_eq!(shape["next"], serde_json::json!({"kind": "end"}));

    let record = run(&url, &setup.alice, &["record", &id]).await;
    assert_eq!(record.code, 0, "{}", record.err);
    assert!(
        record.text().contains("stored (10 bytes"),
        "{}",
        record.text()
    );

    let linked = run(&url, &setup.alice, &["link", &id, "https://example.org/x"]).await;
    assert_eq!(linked.code, 0, "{}", linked.err);
    assert!(linked.text().contains("link: https://example.org/x"));
    let unlinked = run(
        &url,
        &setup.alice,
        &["unlink", &id, "https://example.org/x"],
    )
    .await;
    assert!(!unlinked.text().contains("link:"), "{}", unlinked.text());

    // Nothing needs attention in a space with one stored document.
    let verify = run(&url, &setup.alice, &["verify", "content"]).await;
    assert_eq!(verify.code, 0, "{}{}", verify.text(), verify.err);
    assert!(
        verify.text().contains("verdict: clean"),
        "{}",
        verify.text()
    );
    let sampled = run(
        &url,
        &setup.alice,
        &["verify", "sample", "--part", "0", "--of", "1", "--json"],
    )
    .await;
    assert_eq!(sampled.code, 0, "{}", sampled.err);
    let shape: serde_json::Value = serde_json::from_slice(&sampled.out).expect("JSON");
    assert_eq!(shape["verdict"], "clean");

    // A removal needs a token that may delete, and a reason.
    let denied = run(&url, &setup.reader, &["remove", &id, "--reason", "no"]).await;
    assert_eq!(denied.code, 4, "{}", denied.err);
    let removed = run(
        &url,
        &setup.alice,
        &["remove", &id, "--reason", "not needed"],
    )
    .await;
    assert_eq!(removed.code, 0, "{}", removed.err);
    // After it the document is told as removed, which is `not found`.
    let gone = run(&url, &setup.alice, &["get", &id]).await;
    assert_eq!(gone.code, 3, "{}", gone.err);
}

#[tokio::test]
async fn the_exit_code_of_each_kind_of_ending() {
    let setup = setup().await;
    let url = setup.server.url();
    let absent = format!("sha256:{}", "0".repeat(64));

    // 3: not stored.
    let missing = run(&url, &setup.alice, &["get", &absent]).await;
    assert_eq!(missing.code, 3, "{}", missing.err);
    // 4: a token the server does not know.
    let stranger = tempfile::tempdir().expect("a directory");
    let token = token_file(stranger.path(), "not-a-token-of-this-server-0000000").await;
    let unauthorized = run(&url, &token, &["list"]).await;
    assert_eq!(unauthorized.code, 4, "{}", unauthorized.err);
    // 2: arguments that the parser refuses, a value that is not valid, a missing address, a
    // missing token, an address a token may not be sent to.
    assert_eq!(run(&url, &setup.alice, &["get", "not-an-id"]).await.code, 2);
    assert_eq!(run(&url, &setup.alice, &["no-such-command"]).await.code, 2);
    assert_eq!(run(&url, &setup.alice, &["verify", "sample"]).await.code, 2);
    // A sample that is not one part of one or more.
    assert_eq!(
        run(
            &url,
            &setup.alice,
            &["verify", "sample", "--part", "4", "--of", "4"]
        )
        .await
        .code,
        2
    );
    let no_server = docnook().args(["list"]).output().await.expect("it ran");
    let no_server = Ran::of(no_server);
    assert_eq!(no_server.code, 2);
    assert!(
        no_server.err.contains("no server address"),
        "{}",
        no_server.err
    );
    let no_token = docnook()
        .args(["--server", &url, "list"])
        .output()
        .await
        .expect("it ran");
    let no_token = Ran::of(no_token);
    assert_eq!(no_token.code, 2);
    assert!(no_token.err.contains("no token"), "{}", no_token.err);
    let insecure = run("http://192.0.2.1:9", &setup.alice, &["list"]).await;
    assert_eq!(insecure.code, 2, "{}", insecure.err);
    // 1: nobody answers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let closed = format!("http://{}", listener.local_addr().expect("an address"));
    drop(listener);
    let refused = run(&closed, &setup.alice, &["list"]).await;
    assert_eq!(refused.code, 1, "{}", refused.err);
    // 1: a file that is not there.
    let nofile = run(&url, &setup.alice, &["add", "/no/such/file/anywhere"]).await;
    assert_eq!(nofile.code, 1, "{}", nofile.err);
    // 0: what is asked, and the table in the help.
    let help = docnook().arg("--help").output().await.expect("it ran");
    let help = Ran::of(help);
    assert_eq!(help.code, 0);
    assert!(help.text().contains("Exit codes:"), "{}", help.text());
    assert!(
        help.text().contains("7  a verify found something"),
        "{}",
        help.text()
    );
}

/// The answers that a real server cannot be made to give from a test: a damaged document, a
/// server that is busy, a report that has something to say.
#[tokio::test]
async fn the_endings_a_real_server_does_not_give_here() {
    let directory = tempfile::tempdir().expect("a directory");
    let token = token_file(directory.path(), "throwaway-token-for-canned").await;
    let id = format!("sha256:{}", "1".repeat(64));
    let json = |status: &str, body: &[u8]| {
        answer(
            status,
            &[
                ("Content-Type", "application/json"),
                ("Content-Length", &body.len().to_string()),
            ],
            body,
        )
    };
    let corrupt_body = serde_json::to_vec(&serde_json::json!({
        "kind": "corrupt",
        "added": { "at": 1, "actor": "someone", "value": { "size": 3, "media_type": "text/plain" } }
    }))
    .expect("serialises");
    let busy_body = serde_json::to_vec(&ErrorDto {
        code: "busy".to_owned(),
        message: "the server is holding as much as it may; try again".to_owned(),
    })
    .expect("serialises");
    let report = |verdict: VerdictDto| {
        serde_json::to_vec(&ReportDto {
            level: LevelDto::Exists,
            lines: Vec::new(),
            counts: CountsDto {
                healthy: 0,
                size_mismatch: 0,
                unexpected: 0,
                missing: 0,
                not_stored: 0,
                corrupt: 0,
                set_aside_tried: 0,
                unchecked: 0,
                total: 0,
            },
            verdict,
        })
        .expect("serialises")
    };
    let cases: Vec<(&str, Vec<u8>, Vec<&str>, i32)> = vec![
        // 5: the bytes of the document are damaged.
        (
            "damaged",
            json("500 Internal Server Error", &corrupt_body),
            vec!["get", &id],
            5,
        ),
        // 6: try again later.
        (
            "busy",
            json("503 Service Unavailable", &busy_body),
            vec!["list"],
            6,
        ),
        // 6: and a proxy's 503, which is not the server's.
        (
            "a proxy",
            answer(
                "503 Service Unavailable",
                &[("Content-Length", "4")],
                b"busy",
            ),
            vec!["list"],
            6,
        ),
        // 1: a status and a code this version does not know.
        (
            "a later version",
            json("418 I'm a teapot", br#"{"code":"teapot","message":"no"}"#),
            vec!["list"],
            1,
        ),
        // 7: a verify that found something, and 0 for one that did not.
        (
            "needs attention",
            json("200 OK", &report(VerdictDto::NeedsAttention)),
            vec!["verify"],
            7,
        ),
        (
            "clean",
            json("200 OK", &report(VerdictDto::Clean)),
            vec!["verify"],
            0,
        ),
    ];
    for (name, canned_answer, args, expected) in cases {
        let canned = Canned::with(vec![canned_answer]).await;
        let ran = run(&format!("http://{}", canned.address()), &token, &args).await;
        assert_eq!(ran.code, expected, "{name}: {}{}", ran.text(), ran.err);
    }
}

#[tokio::test]
async fn errors_are_json_on_standard_error_when_asked() {
    let setup = setup().await;
    let url = setup.server.url();
    let absent = format!("sha256:{}", "0".repeat(64));
    let ran = run(&url, &setup.alice, &["get", &absent, "--json"]).await;
    assert_eq!(ran.code, 3);
    assert!(ran.out.is_empty());
    let shape: serde_json::Value = serde_json::from_str(ran.err.trim()).expect("JSON");
    assert_eq!(shape["error"]["exit"], 3);
    assert!(
        shape["error"]["message"]
            .as_str()
            .expect("a message")
            .contains("not stored")
    );
}

/// Arguments the parser refuses are told as JSON when `--json` is among them (found in the raw
/// arguments before the first `--`), and as the parser's own text otherwise.
#[tokio::test]
async fn arguments_the_parser_refuses_are_json_when_asked() {
    let nothing = |args: &[&str]| {
        let mut command = docnook();
        command.args(args);
        async move { Ran::of(command.output().await.expect("it ran")) }
    };
    // (arguments, whether the error is JSON)
    let table: &[(&[&str], bool)] = &[
        (&["--json", "no-such-command"], true),
        (&["no-such-command", "--json"], true),
        (&["get", "--json"], true),
        (&["get", "--json", "--no-such-flag"], true),
        (&["no-such-command"], false),
        (&["get"], false),
        (&["--no-such-flag", "--", "--json"], false),
    ];
    for (args, json) in table {
        let ran = nothing(args).await;
        assert_eq!(ran.code, 2, "{args:?}: {}", ran.err);
        assert!(ran.out.is_empty(), "{args:?}");
        if *json {
            let shape: serde_json::Value = serde_json::from_str(ran.err.trim())
                .unwrap_or_else(|error| panic!("{args:?}: not JSON ({error}): {}", ran.err));
            assert_eq!(shape["error"]["exit"], 2, "{args:?}");
            assert!(
                shape["error"]["message"]
                    .as_str()
                    .expect("a message")
                    .contains("error:"),
                "{args:?}"
            );
        } else {
            assert!(ran.err.starts_with("error:"), "{args:?}: {}", ran.err);
            assert!(serde_json::from_str::<serde_json::Value>(ran.err.trim()).is_err());
        }
    }
    // Help and the version are answers, in text, whatever else is said.
    for args in [&["--json", "--help"][..], &["--json", "--version"][..]] {
        let ran = nothing(args).await;
        assert_eq!(ran.code, 0, "{args:?}: {}", ran.err);
        assert!(serde_json::from_slice::<serde_json::Value>(&ran.out).is_err());
        assert!(!ran.out.is_empty(), "{args:?}");
    }
}

#[tokio::test]
async fn the_token_is_never_printed_and_is_never_an_argument() {
    let setup = setup().await;
    let url = setup.server.url();
    let source = file(setup.directory.path(), "t.txt", b"token test").await;
    let path = source.to_str().expect("utf-8");
    let absent = format!("sha256:{}", "0".repeat(64));
    let commands: Vec<Vec<&str>> = vec![
        vec!["add", path],
        vec!["list"],
        vec!["get", &absent],
        vec!["record", &absent],
        vec!["verify"],
        vec!["add", path, "--json"],
    ];
    for args in commands {
        let ran = run(&url, &setup.alice, &args).await;
        assert!(!ran.text().contains(ALICE), "{args:?}: {}", ran.text());
        assert!(!ran.err.contains(ALICE), "{args:?}: {}", ran.err);
    }
    // The token in the environment is not printed either, and is read.
    let output = docnook()
        .env("DOCNOOK_URL", &url)
        .env("DOCNOOK_TOKEN", ALICE)
        .args(["list", "--json"])
        .output()
        .await
        .expect("it ran");
    let ran = Ran::of(output);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(!ran.text().contains(ALICE) && !ran.err.contains(ALICE));
    // The file named in the environment is read, and the flag outranks it.
    let output = docnook()
        .env("DOCNOOK_URL", &url)
        .env("DOCNOOK_TOKEN_FILE", &setup.reader)
        .env("DOCNOOK_TOKEN", "not-this-one-0000000000000000000")
        .args(["list"])
        .output()
        .await
        .expect("it ran");
    assert_eq!(Ran::of(output).code, 0);
    // There is no `--token`: a secret in an argument is in the process list.
    let argument = docnook()
        .args(["--server", &url, "--token", ALICE, "list"])
        .output()
        .await
        .expect("it ran");
    let argument = Ran::of(argument);
    assert_eq!(argument.code, 2);
    assert!(!argument.err.contains(ALICE), "{}", argument.err);
}

#[cfg(unix)]
#[tokio::test]
async fn a_token_file_that_others_can_read_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let setup = setup().await;
    let url = setup.server.url();
    tokio::fs::set_permissions(&setup.alice, std::fs::Permissions::from_mode(0o644))
        .await
        .expect("permissions");
    let refused = run(&url, &setup.alice, &["list"]).await;
    assert_eq!(refused.code, 2);
    assert!(
        refused.err.contains("can be read by others"),
        "{}",
        refused.err
    );
    assert!(!refused.err.contains(ALICE));
    let allowed = run(&url, &setup.alice, &["--allow-insecure-token-file", "list"]).await;
    assert_eq!(allowed.code, 0, "{}", allowed.err);
}

/// More documents than the most a page holds, so that `list` has to follow `next`.
#[tokio::test]
async fn list_follows_every_page_and_joins_them() {
    let setup = setup().await;
    let url = setup.server.url();
    let client = setup.server.client(ALICE);
    let count = 205;
    let mut ids = Vec::new();
    for n in 0..count {
        let upload = Upload::from_bytes(format!("document {n}").into_bytes(), Meta::default())
            .await
            .expect("an upload");
        ids.push(upload.id().to_string());
        client.add(upload).await.expect("added");
    }
    ids.sort();

    let lines = run(&url, &setup.alice, &["list"]).await;
    assert_eq!(lines.code, 0, "{}", lines.err);
    let text = lines.text();
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), count);
    let listed: Vec<&str> = rows
        .iter()
        .map(|row| row.split('\t').next().expect("an id"))
        .collect();
    assert_eq!(listed, ids.iter().map(String::as_str).collect::<Vec<_>>());
    for row in &rows {
        let columns: Vec<&str> = row.split('\t').collect();
        assert_eq!(columns.len(), 5, "{row}");
        assert_eq!(columns[1], "stored", "{row}");
        assert_eq!(columns[3], "text/plain", "{row}");
        assert_eq!(columns[4], "-", "{row}");
    }

    // One answer, whose `next` is the end that was reached.
    let json = run(&url, &setup.alice, &["list", "--json"]).await;
    assert_eq!(json.code, 0, "{}", json.err);
    let shape: serde_json::Value = serde_json::from_slice(&json.out).expect("JSON");
    assert_eq!(shape["summaries"].as_array().map(Vec::len), Some(count));
    assert_eq!(shape["next"], serde_json::json!({"kind": "end"}));

    // The ids alone are the one answer the server always gave.
    let only = run(&url, &setup.alice, &["list", "--ids"]).await;
    assert_eq!(only.text().lines().collect::<Vec<_>>(), ids);
}

#[tokio::test]
async fn a_line_says_what_became_of_the_document() {
    let setup = setup().await;
    let url = setup.server.url();
    let source = file(setup.directory.path(), "gone.txt", b"to be removed").await;
    let added = run(
        &url,
        &setup.alice,
        &[
            "add",
            source.to_str().expect("utf-8"),
            "--media-type",
            "text/plain",
        ],
    )
    .await;
    let id = added
        .text()
        .split_whitespace()
        .next()
        .expect("an id")
        .to_owned();
    run(
        &url,
        &setup.alice,
        &["remove", &id, "--reason", "not needed"],
    )
    .await;
    let lines = run(&url, &setup.alice, &["list"]).await;
    assert_eq!(
        lines.text(),
        format!("{id}\tremoved\t13\ttext/plain\tgone.txt\n")
    );
}

fn json_answer(status: &str, body: &[u8]) -> Vec<u8> {
    answer(
        status,
        &[
            ("Content-Type", "application/json"),
            ("Content-Length", &body.len().to_string()),
        ],
        body,
    )
}

/// A server without `/v1/summaries` answers a path it does not have; the command ends with a
/// sentence that says so and what to check, prints no line, and `--ids` is the way that still
/// works there.
#[tokio::test]
async fn list_against_a_server_without_the_summaries_says_what_is_wrong() {
    let directory = tempfile::tempdir().expect("a directory");
    let token = token_file(directory.path(), "throwaway-token-for-canned").await;
    let not_found = serde_json::to_vec(&ErrorDto {
        code: "not_found".to_owned(),
        message: "no such path".to_owned(),
    })
    .expect("serialises");
    let cases = [
        (
            "an older server",
            json_answer("404 Not Found", &not_found),
            "no such path",
        ),
        (
            "a proxy's page",
            answer(
                "404 Not Found",
                &[("Content-Type", "text/html"), ("Content-Length", "9")],
                b"not found",
            ),
            "status 404",
        ),
        (
            "an answer with no body",
            answer("404 Not Found", &[("Content-Length", "0")], b""),
            "status 404",
        ),
    ];
    for (name, canned_answer, says) in cases {
        let canned = Canned::with(vec![canned_answer]).await;
        let ran = run(&format!("http://{}", canned.address()), &token, &["list"]).await;
        assert_eq!(ran.code, 1, "{name}: {}", ran.err);
        assert!(ran.out.is_empty(), "{name}: {}", ran.text());
        assert!(ran.err.contains(says), "{name}: {}", ran.err);
        assert!(ran.err.starts_with("docnook: "), "{name}: {}", ran.err);
    }
    // The older server's wording says where to look.
    let canned = Canned::with(vec![json_answer("404 Not Found", &not_found)]).await;
    let ran = run(&format!("http://{}", canned.address()), &token, &["list"]).await;
    assert!(
        ran.err
            .contains("check the address and the version of the server"),
        "{}",
        ran.err
    );
}

#[tokio::test]
async fn a_next_that_is_not_an_id_ends_the_list_and_prints_none_of_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let token = token_file(directory.path(), "throwaway-token-for-canned").await;
    let id = format!("sha256:{}", "1".repeat(64));
    let page = serde_json::to_vec(&serde_json::json!({
        "summaries": [{
            "document": id,
            "content": { "kind": "absent" },
            "conflicts": [],
            "completeness": "complete",
            "last_at": null,
            "unknown": [],
            "unreadable": []
        }],
        "next": { "kind": "after", "document": "not an id" }
    }))
    .expect("serialises");
    for args in [vec!["list"], vec!["list", "--json"]] {
        let canned = Canned::with(vec![json_answer("200 OK", &page)]).await;
        let ran = run(&format!("http://{}", canned.address()), &token, &args).await;
        assert_eq!(ran.code, 1, "{args:?}: {}", ran.err);
        assert!(ran.out.is_empty(), "{args:?}: {}", ran.text());
        assert!(
            ran.err.contains("cannot be read") && ran.err.contains("not an id"),
            "{args:?}: {}",
            ran.err
        );
    }
}
