//! `docnook mcp` as a process, spoken to over its standard input and output by an MCP
//! client: that it starts, offers its tools, and adds a document and gets it back, and that
//! nothing but the protocol is on its standard output. The tools themselves are tried as
//! functions in the module `mcp` of the binary.
#![cfg(feature = "cli")]

mod support;

use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use support::{ALICE, TestServer, token_file};
use tokio::process::Command;

fn arguments(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    match value {
        serde_json::Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

#[tokio::test]
async fn a_client_adds_a_document_and_gets_it_back_over_stdio() {
    let server = TestServer::start().await;
    let directory = tempfile::tempdir().expect("a directory");
    let root = directory.path().join("root");
    let secrets = directory.path().join("secrets");
    tokio::fs::create_dir(&root).await.expect("a directory");
    tokio::fs::create_dir(&secrets).await.expect("a directory");
    let token = token_file(&secrets, ALICE).await;

    let command = Command::new(env!("CARGO_BIN_EXE_docnook")).configure(|command| {
        command
            .env_clear()
            .args(["--server", &server.url(), "--token-file"])
            .arg(&token)
            .arg("mcp")
            .arg("--root")
            .arg(&root);
    });
    let client =
        ().serve(TokioChildProcess::new(command).expect("spawned"))
            .await
            .expect("the server answers");

    let listed = client.list_tools(None).await.expect("tools");
    let names: Vec<String> = listed
        .tools
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    for expected in [
        "doc_add",
        "doc_get",
        "doc_save",
        "doc_verify",
        "doc_set_aside",
    ] {
        assert!(
            names.contains(&expected.to_owned()),
            "{expected} in {names:?}"
        );
    }

    let text = "reference text kept over stdio";
    let added = client
        .call_tool(
            CallToolRequestParams::new("doc_add").with_arguments(arguments(
                serde_json::json!({ "source": { "content": text }, "media_type": "text/markdown" }),
            )),
        )
        .await
        .expect("added");
    assert_eq!(added.is_error, Some(false), "{added:?}");
    let shape = added.structured_content.expect("structured");
    let id = shape["record"]["document"]
        .as_str()
        .expect("an id")
        .to_owned();

    let got = client
        .call_tool(
            CallToolRequestParams::new("doc_get")
                .with_arguments(arguments(serde_json::json!({ "id": id }))),
        )
        .await
        .expect("got");
    assert_eq!(got.is_error, Some(false));
    let shape = got.structured_content.expect("structured");
    assert_eq!(shape["text"], text);
    assert_eq!(shape["media_type"], "text/markdown");

    // A failure is a result with `isError`, not an error of the protocol.
    let absent = format!("sha256:{}", "0".repeat(64));
    let missing = client
        .call_tool(
            CallToolRequestParams::new("doc_get")
                .with_arguments(arguments(serde_json::json!({ "id": absent }))),
        )
        .await
        .expect("a result");
    assert_eq!(missing.is_error, Some(true));
    let shape = missing.structured_content.expect("structured");
    assert_eq!(shape["error"]["kind"], "server");
    assert!(!shape.to_string().contains(ALICE));

    client.cancel().await.expect("closed");
}

#[tokio::test]
async fn read_only_offers_only_the_tools_that_read() {
    let server = TestServer::start().await;
    let directory = tempfile::tempdir().expect("a directory");
    let token = token_file(directory.path(), ALICE).await;
    let command = Command::new(env!("CARGO_BIN_EXE_docnook")).configure(|command| {
        command
            .env_clear()
            .env("DOCNOOK_URL", server.url())
            .env("DOCNOOK_TOKEN_FILE", &token)
            .args(["mcp", "--read-only"])
            .current_dir(directory.path());
    });
    let client =
        ().serve(TokioChildProcess::new(command).expect("spawned"))
            .await
            .expect("the server answers");
    let listed = client.list_tools(None).await.expect("tools");
    // Every tool that is offered says it is read only, and there are some: what is offered is
    // what the annotations say, and the test keeps no list of names that says it again.
    assert!(!listed.tools.is_empty());
    for tool in &listed.tools {
        let read_only = tool
            .annotations
            .as_ref()
            .and_then(|hints| hints.read_only_hint);
        assert_eq!(read_only, Some(true), "{} is offered", tool.name);
    }
    // A tool that is not offered is not there to call.
    let call = client
        .call_tool(
            CallToolRequestParams::new("doc_add").with_arguments(arguments(
                serde_json::json!({ "source": { "content": "x" } }),
            )),
        )
        .await;
    assert!(
        call.is_err() || call.expect("a result").is_error == Some(true),
        "a tool that is not offered was called"
    );
    client.cancel().await.expect("closed");
}

#[tokio::test]
async fn the_server_does_not_start_without_an_address_and_a_token() {
    let output = Command::new(env!("CARGO_BIN_EXE_docnook"))
        .env_clear()
        .arg("mcp")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .expect("it ran");
    assert_eq!(output.status.code(), Some(2));
    // Nothing but the protocol goes to standard output, and nothing is a protocol here.
    assert!(output.stdout.is_empty());
}
